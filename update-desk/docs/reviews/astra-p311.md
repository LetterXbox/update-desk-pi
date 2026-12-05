# GPT-6 Astra review P311: the revised DESIGN section 15 (Stage 1: changes required)

- **Review:** GPT-6 Astra, round P311 (2026-11-16), in its own checkout,
  of `git show d70bdd4`. That commit revises DESIGN section 15 to answer
  P310 and was written by Opus 5.5 through a helper session. Design read
  only; no builds, tests, root or network operations.
- **Verdict:** **Stage 1: changes required** (P311-C1 to C3, all Medium).
  - P310 C1, C3, C4, C7, C8, C10, C11 and C13: **closed** (C8 as draft
    contract only).
  - P310 C2, C5, C6, C9 and C12: **partly closed**, continued in P311-C1,
    C2, C4, C5 and C6.
  - P311-C4 (pip origin, Medium) applies to later pip support and does not
    block Stage 1.
  - P311-C5 and C6 (High) are Stage 2 only. 15.4 is *directionally sound,
    not accepted for construction*.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`d70bdd4`.

---

## Part 1 — Review text (P311)

> **Stage 1 verdict: CHANGES REQUIRED.**
>
> Review of `d70bdd4`, against P310 and the owner’s decision. Stage 1 needs the focused corrections in P311-C1–C3 below. The deferred-method and Stage 2 findings do not block Stage 1 while their gates remain enforced.
>
> All line references are to `update-desk/docs/DESIGN.md` at `d70bdd4`. “Closed” means addressed in the design contract, not verified in implementation. This review made no edits and ran no builds, tests, root operations or network operations.
>
> | P310 finding | Status | Reason |
> |---|---|---|
> | **C1 — Control-channel program readers** | **Closed** | §§15.2.9 and 15.3 restrict control to fixed metadata operations and refuse system-context program readers. §15.6 preserves that boundary. |
> | **C2 — Origin continuity** | **Partly closed** | §15.2.2 adds binding, unresolved-origin handling and dispatch revalidation. However, its pip rule still mistakes missing provenance plus current configuration for established historical origin; see P311-C4. Pip remains gated out of Stage 1. |
> | **C3 — Execution identity** | **Closed** | §15.2.4 retains protected-identity and UID-collision refusals, account-evidence labels and the local-account gate. §15.6 applies these to queued and recovered work. |
> | **C4 — Command health checks** | **Closed** | Command checks cannot run as root; approval is checked before every invocation and discloses repeated automatic execution. Stage 1 disables them entirely. |
> | **C5 — Host-operation exclusion** | **Partly closed** | Updates, restores, incident mutations, duplicate enrolments and quarantine transfer now share an explicit rule. Scheduled operations and already-running reads remain insufficiently coordinated; see P311-C1. |
> | **C6 — System-package target** | **Partly closed** | The vector, signed effect set, dpkg checks and separate removal approval address most of the finding. The reduced selection still needs explicit solver and exclusion rules; see P311-C2. |
> | **C7 — Capture and quarantine** | **Closed** | §15.2.8 distinguishes partial collection from durable-save failure, bounds collection, preserves uncertainty precedence and quarantines capture-and-stop. |
> | **C8 — Reproduction authorization and backups** | **Closed** | §15.4.4 requires a separate owner click and snapshot, distinguishes the backups and selects a passing baseline rather than silently restoring the broken pre-fix state. This is draft-contract closure only. |
> | **C9 — Recoverable grant lifecycle** | **Partly closed** | Durable states, retained cleanup records and non-revivable renewal are improvements. Opening still needs explicit serialization against expiry/close, and final verification needs an unambiguous cleanup prerequisite; see P311-C5 and the Stage 2 notes. |
> | **C10 — Limits of revocation** | **Closed** | §§15.4.1 and 15.4.7 correctly distinguish managed-path revocation and host-reported cleanup from proof that unrestricted root access ended. |
> | **C11 — Attempted grants and clearing** | **Closed** | The label precedes dispatch, historical classifications persist, and clearing is explicitly an owner attestation. |
> | **C12 — Redaction semantics and runtime** | **Partly closed** | Supported semantics, reference comparison and fail-closed scanning are specified. The contract still needs to handle inputs truncated before scanning, including saved incident logs; see P311-C6. |
> | **C13 — Stage 1 gates and acceptance** | **Closed** | The explicit gates and A1–A17 substantially cover the requested scope. Extend those cases to cover the corrections below; the original applicability gap is addressed. |
>
> **New findings**
>
> 1. **P311-C1 — Medium — Scheduled operations can overlap a host operation.**  
>    **Lines:** 17614–17629, 17640–17642.
>
>    Scheduled checks are classified as reads that take no lock, but the system check runs `apt-refresh` and a plan. These change apt metadata/download state. Moreover, deferring a check while a lock is held does not account for a check admitted immediately before the lock was acquired.
>
>    **Failure scenario:** a daily check begins, then an update acquires the host lock and temporarily stops a service for backup. The earlier check observes the temporary failure and subsequently publishes *Not working*. A refresh or planning operation can likewise remain active during update or restore work despite the stated exclusion rule.
>
>    **Suggested direction:** give refresh/planning operations an explicit place in host-operation scheduling. Coordinate read admission with mutation admission: drain outstanding reads, or invalidate their results if a mutation overlaps. Exempt the owning operation’s own verification reads explicitly. Extend A12 with an already-running scheduled check.
>
> 2. **P311-C2 — Medium — The reduced system selection does not bind exclusions to the actual effect set.**  
>    **Lines:** 17645–17666.
>
>    Dispatch resolves the “whole pending upgrade,” while *Upgrade without the held-back packages* freezes a reduced vector. The contract does not explicitly say how exclusions constrain that resolution or interact with the additional-upgradable-package rule.
>
>    **Failure scenario:** the owner excludes held-back package B and selects the remaining packages. A remaining package’s dependency resolution brings B back into the plan. An implementation can either reject the reduced selection indefinitely or include B in the signed effect set despite the displayed exclusion.
>
>    **Suggested direction:** freeze both selected and excluded sets. Require excluded packages to remain unchanged throughout the planned effect set, including dependency effects; stop if selected packages cannot satisfy that constraint. Define vector comparison against this reduced selection. Add a successful reduced-selection case and an excluded-dependency refusal case.
>
> 3. **P311-C3 — Medium — Successful restoration unnecessarily cancels other selected updates on the host.**  
>    **Lines:** 17743–17754.
>
>    Step 8 unconditionally skips the failed host’s remaining items. The retained owner requirement and §14.5 distinguish a successfully restored failure from a failed restore that leaves the host quarantined.
>
>    **Failure scenario:** selected package A fails its health check and is successfully restored and verified. Selected package B on the same host is nevertheless skipped, although the host is no longer uncertain.
>
>    **Suggested direction:** continue eligible same-host items after *failed, restored*. Skip or block them when the host remains quarantined, uncertain or otherwise unsafe. Extend A6 to include a second selected item on the same host.
>
> 4. **P311-C4 — Medium — Deferred pip origin binding still treats missing provenance as proof.**  
>    **Line:** 17532. **Scope:** later pip support; not a Stage 1 blocker.
>
>    Absence of `direct_url.json` does not establish which index supplied an installed distribution. Current pip configuration does not establish the configuration used for its installation.
>
>    **Failure scenario:** a package was installed from private index A, which leaves no `direct_url.json`; the configuration now names index B. Card acceptance treats B as established origin and permits a same-name package substitution without attestation.
>
>    **Suggested direction:** classify this provenance as unresolved unless positive evidence binds the installation to the proposed index. Require owner attestation or explicitly adopt a narrower source-policy guarantee before enabling pip.
>
> 5. **P311-C5 — High — Grant opening can race expiry or closure.**  
>    **Lines:** 17952–17967, 17974–17980. **Scope:** Stage 2 only.
>
>    Installing expiry machinery before sudo authority fixes the original ordering problem, but the draft does not serialize enabling authority against expiry/close.
>
>    **Failure scenario:** opening installs the timer and then stalls. Expiry cleanup runs and removes the not-yet-created sudoers entry. The opening operation resumes and installs that entry after cleanup has completed.
>
>    **Suggested direction:** use a host-side serialized, monotonic transition that rechecks deadline and cancellation immediately before enabling authority. Closing must fence every pending opener. Specify crash reconciliation for an installed entry whose active-state acknowledgement was never recorded.
>
> 6. **P311-C6 — High — Scanning a whole saved input does not undo earlier truncation.**  
>    **Lines:** 17730, 17946–17948, 18019–18024. **Scope:** Stage 2 provider transmission.
>
>    Stage 1 saves capped output. Stage 2’s “scan before any cut” rule cannot recover context already discarded during that capture. The new 1 MiB input boundary also needs explicit incomplete-input handling.
>
>    **Failure scenario:** capture ends inside a credential before the suffix or delimiter needed by its detection rule. Later, the scanner successfully scans the entire saved fragment and sends it because the complete secret pattern is absent.
>
>    **Suggested direction:** preserve truncation/completeness metadata through capture and transmission. Define conservative handling of incomplete boundary fragments, including multiline secrets; block or discard unsafe fragments. Exercise this with already-capped incident logs, not only complete scanner fixtures.
>
> **§15.4 notes — directionally sound, not accepted for construction**
>
> Before Stage 2 is built:
>
> - Resolve **P311-C5** and **P311-C6**.
> - Make the lifecycle consistent: line 17886 says a grant exists only in *granted*, but *deciding* still needs its closing or uncertain grant record. Keep that record associated until reconciliation finishes.
> - Specify what must finish before final verification. Entering *closing* and reconciling submitted commands must not be mistaken for completion of managed revocation and cleanup. Unknown outstanding mutation must retain quarantine.
> - Define Stop, abandonment, timeout and restart transitions explicitly, including whether an incident may receive a newly approved grant after an earlier grant closes.
> - Pin incident baselines against ordinary backup pruning. B0 must not automatically be described as “last working” when its recorded pre-update checks failed; define the outcome when no passing baseline exists.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. DESIGN section 15 is
revised in place, and the subsections named below are its current text.

**Stage 1**
- **P311-C1 (Medium): scheduling.** 15.2.5, *Scheduling*, *The lock's
  epoch* and *Drain*:
  - host operations fall into three classes. *Mutations* and *apt
    maintenance* (the scheduled check's `apt-refresh`, `apt-plan`,
    `apt-plan-system` and `apt-keep`, which change apt's lists and caches)
    hold the lock exclusively; apt maintenance runs at the lowest priority.
    *Reads* share the host;
  - an update item's own refresh and plan run under its lock;
  - the lock carries a durable, monotonic epoch, which rises each time an
    exclusive holder takes it. A read records the epoch at admission and is
    published only if the epoch is unchanged and no exclusive holder is
    present when it ends. Otherwise its result is *overlapped*: discarded,
    recorded, and run again after release;
  - an exclusive taker stops admitting reads, then waits up to 60 seconds
    for the reads in flight to drain before it proceeds;
  - *Not working* is published only from a read that was not overlapped;
  - the owning operation's pre-start, verification, restore-confirmation
    and capture reads are exempt.

  A12 now covers a scheduled check already running when an update takes the
  lock while a backup stops a service.
- **P311-C2 (Medium): the reduced selection.** 15.2.6:
  - the click freezes the selected set S (each package at its candidate)
    and the excluded set X (each at its installed version); together they
    are the whole vector, and X is empty on the full row;
  - the plan resolves S only;
  - its effect set must hold every package of S at its frozen candidate,
    and no package of X in any form, dependency effects included.
    Otherwise the item stops before any change with *excluded package
    needed: ⟨S package⟩ requires a change to ⟨X package⟩*;
  - an upgrade outside S and X is *changed since the click*;
  - the post-checks confirm that every package of X is at its frozen
    version;
  - *Upgrade without the held-back packages* is a click with X set to the
    held-back packages, under the same rules.

  New cases: A18 (a successful reduced selection, with X unchanged outside
  the desk) and A19 (an excluded dependency, refused before any change).
- **P311-C3 (Medium): continuing after a restore.** 15.2.8, step 8:
  - after *failed, restored*, with the restore's version and health
    confirmation passed and no quarantine, the same host's remaining items
    continue, each through its own pre-start checks;
  - they are skipped only while the host is quarantined or uncertain: a
    failed or unconfirmed restore, a capture-and-stop, or an unsaved
    record.

  A6 now includes a second selected item on the same host, which runs
  after the restore.
- **P311-C4 (Medium; later pip support): pip origin.** 15.2.2:
  - the pip row is *unresolved* unless a record of the installation names
    its index, so the owner attests the index before pip is enabled. No
    narrower source-policy guarantee is adopted;
  - the general rule now reads: an origin is established only by a record
    of the installation itself, and current configuration alone never
    establishes historical origin.

**Stage 2** (15.4, still a draft)
- **P311-C5 (High): grant opening against expiry and close.** 15.4.6,
  *Serialized transitions*:
  - every grant verb and the expiry machinery take one root-only lock on
    the grant record, whose state only moves forward;
  - the opener enables authority only inside the lock, after re-checking
    *opening* and the deadline. It installs the entry (written aside,
    accepted by `visudo -c`, renamed in) and records *active* in the same
    critical section;
  - close and expiry record *closing* first, which fences every pending
    opener;
  - crash reconciliation, at every wrapper call and at the boot sweep,
    removes an incident entry whose record is missing or not *active*, and
    moves its grant to *closing*.
- **P311-C6 (High): input already cut.** 15.4.8, *Already-cut input*, and
  15.2.8 step 5:
  - capture and the command log keep each part's completeness and cut
    positions;
  - before transmission, each boundary fragment is discarded and replaced
    with `[cut: not sent]`. The fragment is the cut line and, for a
    multiline form such as a PEM block, everything from an unmatched opener
    to the cut;
  - a part without completeness metadata is not sent;
  - the regression suite includes already-capped incident logs, with
    secrets cut at every boundary.
- **The 15.4 notes.** They are listed at the head of 15.4. Four are
  resolved in a few lines, for confirmation in Stage 2's review:
  - the lifecycle: a grant belongs to its incident from *requested* until
    *closed*, or reconciled from *uncertain*, and the incident stays in
    *granted* or *deciding* meanwhile (15.4.2);
  - final verification needs a *closed* grant, with revocation and cleanup
    accounted for. A grant left *uncertain*, or an unknown outstanding
    mutation, gives no result and keeps the quarantine (15.4.5, step 5);
  - backups an unresolved incident names are pinned against pruning
    (15.4.4);
  - B0 is called *last working* only if its recorded checks passed. With no
    passing backup, no restore is offered by default, and the owner may name
    one (15.4.4).

  **Left open:** the Stop, abandonment, timeout and restart transitions,
  including whether an incident may receive a newly approved grant after an
  earlier one closes.

The section is now DESIGN.md lines 17400 to 18303. The triage (15.6) and
15.7 are unchanged.
