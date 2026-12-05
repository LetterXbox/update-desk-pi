# GPT-6 Astra review P313: the third revision of DESIGN section 15 (Stage 1: accepted)

- **Review:** GPT-6 Astra, round P313 (2026-11-16), in its own checkout,
  of `git show 82447b2`. That commit revises DESIGN section 15 to answer
  P312 and was written by Opus 5.5 through a helper session. Design read
  only; no builds, tests, root or network operations.
- **Verdict:** **Stage 1 accepted** (design contract: 15.1 to 15.3, 15.5
  and 15.6) for implementation, with its stated gates. P312-C1 is closed.
  - Stage 2 only: **P313-C1 (Medium)**, the active-only admission rule
    blocks lifecycle verbs; and **P313-C2 (High)**, Stop does not cover a
    grant that is still opening.
  - 15.4 is **not accepted for construction**. Its Transitions contract
    partly closes the open item, and Stage 2 needs a full contract
    re-review before it is built.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`82447b2`.

---

## Part 1 — Review text (P313)

> **Stage 1 verdict: ACCEPTED.**
>
> Reviewed `82447b2`. The Stage 1 contract is sound enough to begin implementation with its stated gates. This is design-contract acceptance; no edits, commits, builds, tests, root or network operations were performed.
>
> **P312-C1: CLOSED.** `update-desk/docs/DESIGN.md:17531` explicitly defines apt’s guarantee as a signed source policy, without claiming historical provenance. The source fields are frozen and revalidated before execution; unresolved sources remain unavailable in Stage 1. The checker, approval gate and A10/A20 agree. Pip retains its installation-record requirement.
>
> No new Stage 1 blockers. The following findings concern Stage 2 only:
>
> 1. **P313-C1 — Medium — The active-only admission rule prevents required lifecycle operations.**
>
>    **Lines:** `update-desk/docs/DESIGN.md:18052–18055`; also `:18010–18011`.
>
>    The rule covers every grant verb but refuses requests naming anything other than the current *active* grant. Opening, reconciliation and cleanup necessarily operate on grants in other states.
>
>    **Failure scenario:** an open reply is lost and the grant subsequently expires. Restart recovery calls `grant-status`, but the active-only rule rejects it. Likewise, a cleanup retry for a *closing* grant is rejected, leaving reconciliation and quarantine stuck.
>
>    **Suggested direction:** specify admission by verb and state. Require the current active grant for `ud_host_run` and renewal; permit appropriately authenticated open, status and idempotent close operations in their required states. Scope lifecycle idempotency to the grant identity, rather than only the incident, so a second grant cannot reuse the first grant’s result. Historical status or cleanup must never affect a newer grant.
>
> 2. **P313-C2 — High — Stop does not cover a grant that is still opening.**
>
>    **Lines:** `update-desk/docs/DESIGN.md:18056–18068`.
>
>    Stop is defined only for an *active* grant. The serialized closing mechanism can fence an opener, but the transitions do not require Stop or abandonment to invoke it while the grant is *requested* or *opening*.
>
>    **Failure scenario:** the owner approves a plan, `grant-open` stalls before installing sudo authority, and the owner presses Stop. Because the grant is not active, no closing transition is required. The opener resumes before its deadline and installs authority after Stop.
>
>    **Suggested direction:** make Stop durable across pre-grant work, *requested* and *opening*. Prevent any subsequent opening dispatch, fence an already-dispatched opener through serialized closure, and reconcile whether authority existed. Restart must preserve that cancellation intent. Retain the host lock and quarantine until outstanding work and managed cleanup are accounted for.
>
> **15.4 notes:** The Transitions contract **partly closes** the open item. It now addresses active-grant Stop and timeout, abandonment prerequisites, durable restart recovery, host-lock retention, and separately approved second grants with distinct identities.
>
> Before Stage 2 is built, resolve **P313-C1 and P313-C2** and complete the promised Stage 2 contract re-review. That review should confirm the existing grant-opening race protections, cleanup prerequisites, baseline retention and truncated-input redaction rules together with the corrected transitions. Section 15.4 remains **not accepted for construction**; this does not block Stage 1.

---

## Part 2 — Responses

- **Stage 1 accepted.** PLAN gains milestone M9 (decision 77): Task 33
  builds Stage 1 against section 15 at `82447b2`, and its VM acceptance
  cases A1 to A20 run on the test VM before any real server.
- **P313-C1 and P313-C2** are carried as Stage 2 entry conditions in PLAN
  Task 34, together with the full 15.4 contract re-review Astra asks
  for. They are answered when Stage 2's design work resumes, after
  Stage 1.
