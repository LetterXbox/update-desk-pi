# GPT-6 Astra review P312: the second revision of DESIGN section 15 (Stage 1: changes required, one finding)

- **Review:** GPT-6 Astra, round P312 (2026-11-16), in its own checkout,
  of `git show 131333f`. That commit revises DESIGN section 15 to answer
  P311 and was written by Opus 5.5 through a helper session. Design read
  only; no builds, tests, root or network operations.
- **Verdict:** **Stage 1: changes required**, for one finding.
  - P311-C1, C2 and C3 are **closed**. C4 is **closed** for deferred pip
    support.
  - P311-C5 and C6: the **direction is sound**, for Stage 2 only.
  - **P312-C1 (Medium):** the universal historical-origin rule conflicts
    with Stage 1's apt binding.
  - 15.4 is still a draft. Its Stop, abandonment, timeout and restart
    transitions must be completed before Stage 2 is built.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`131333f`.

---

## Part 1 — Review text (P312)

> **Stage 1 verdict: CHANGES REQUIRED — one new contract conflict, P312-C1.**
>
> Reviewed `131333f`. References below are to `update-desk/docs/DESIGN.md` at that commit. Closure means design-contract closure; no edits, builds, tests, root or network operations were performed.
>
> | P311 finding | Status | Reason |
> |---|---|---|
> | **C1 — Scheduled operations and host lock** | **Closed** | Lines 17631–17653 give apt maintenance exclusive ownership, coordinate read admission through draining and epochs, discard overlapping results, and exempt the owning operation’s evidence reads. A12 covers an already-running check. |
> | **C2 — Reduced system selection** | **Closed** | Lines 17668–17697 freeze selected and excluded sets, constrain dependency effects, refuse changes to excluded packages, and verify their versions afterward. A18/A19 cover success and excluded-dependency refusal. |
> | **C3 — Continue after verified restore** | **Closed** | Lines 17786–17793 explicitly continue eligible same-host items after confirmed restoration without quarantine. A6 now exercises that continuation. |
> | **C4 — Pip origin** | **Closed for deferred pip support** | Line 17532 no longer treats missing `direct_url.json` or current configuration as historical provenance. Missing installation evidence requires attestation. However, extending that rule to every method creates P312-C1 below. |
> | **C5 — Grant opening versus expiry/close** | **Direction sound; Stage 2 only** | Lines 18035–18046 serialize transitions, fence pending openers, recheck expiry before enabling authority, and reconcile interrupted installation. |
> | **C6 — Previously truncated input** | **Direction sound; Stage 2 only** | Lines 18096–18104 preserve completeness metadata, suppress cut fragments and unmatched multiline forms, withhold parts lacking metadata, and require already-capped regression fixtures. |
>
> **New findings**
>
> **P312-C1 — Medium — The universal historical-origin rule conflicts with Stage 1’s apt binding.**
>
> **Reference:** `update-desk/docs/DESIGN.md:17537–17544`, together with the apt row at line 17530 and the approval gate at lines 18148–18151.
>
> The apt binding establishes installed identity through `dpkg-query` and obtains origin from current apt sources and the candidate plan. Those observations do not establish which repository supplied the installed package. The newly universal rule nevertheless requires a record of the installation itself and explicitly rejects current configuration as historical proof.
>
> **Concrete failure scenario:** an ordinary Debian package has an available update from the configured archive, but no retained installation record binding it to that archive. Following the new general rule makes its origin unresolved; Stage 1 then disables Update because approval-dependent cards are unavailable. Following the apt table as sufficient instead bypasses the historical-origin requirement. This directly affects Stage 1’s core apt acceptance cases.
>
> **Suggested direction:** define apt’s guarantee explicitly. Either adopt a clearly stated apt-specific policy binding updates to the host’s configured sources and frozen candidate origin, without claiming historical provenance, or specify the positive installation evidence required and a viable Stage 1 path when it is absent. Align the checker, approval gate and apt acceptance cases with that choice. Keep pip’s corrected unresolved-origin rule.
>
> **15.4 notes**
>
> C5 and C6 are sound contract directions; §15.4 remains a draft, not accepted for construction. The grant-association, verification prerequisite, backup-pinning and no-passing-baseline directions address their previous notes.
>
> Before Stage 2 is built, complete the explicitly open **Stop, abandonment, timeout and restart transition contract** (`update-desk/docs/DESIGN.md:17912–17915`). Specify grant closure and reconciliation, outstanding-command handling, quarantine and host-lock disposition, and whether another owner-approved grant may follow a closed grant within the same incident. If allowed, give that grant a distinct identity so delayed requests from the earlier grant cannot affect it.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. DESIGN section 15 is
revised in place.

- **P312-C1 (Medium): apt origin against the historical-origin rule.**
  Coordinator's decision, applied: each method declares its guarantee. The
  universal historical rule is gone. 15.2.2, *Origin guarantees,
  revalidated at dispatch*, has one row per method, giving its guarantee and
  when it is established or unresolved:
  - **apt: source policy.** The update comes from the host's configured,
    signed apt sources, as apt's pin priorities resolve the candidate. The
    desk does not claim to know which repository first installed the
    package.
    - The plan reports each candidate's archive, suite, component,
      repository URI and the key that verified its `Release` file (new
      plan fields).
    - These are frozen at the click and re-read at pre-start and just
      before the method runs.
    - An unsigned, `trusted=yes` or insecure source, or an ambiguous
      candidate origin, is unresolved.
  - **pip: installation record.** It is unresolved without a record of the
    installation, as P311-C4 corrected, so the owner attests the index
    before pip is enabled.
  - **npm: installation record.** The lock record's `resolved` must name
    the registry the account's current configuration names for the scope.
  - **container: configuration binding**, to the image reference in the
    effective configuration.
  - **brew: tap binding**, to the tap the receipt names.
  - **archive: repository and checksum.**

  What every method shares:
  - fields are read from files or fixed metadata reads;
  - an origin supplied by the environment is unresolved;
  - an unresolved origin needs approval, which keeps the item unavailable in
    Stage 1.

  Aligned with this:
  - 15.1's *What a card can cause*;
  - the checker list (15.3) and Stage 1's build list, which read "origin
    guarantees";
  - the incident record and the A8 triage row;
  - A10, which adds an apt candidate from another archive, suite or key;
  - the new A20: an apt candidate from an unsigned or `trusted=yes` source
    gets no Update control, and `POST /updates` refuses it.
- **The 15.4 transitions (Stage 2).** 15.4.6, *Transitions*, and item 6 of
  the list at the head of 15.4, now resolved:
  - **Grant identity:** each grant has its own id (incident and sequence
    number), named by every grant verb, every `ud_host_run` admission and
    the host's record. A request for any grant but the current *active*
    one is refused;
  - **Stop and timeout:** the active grant goes to *closing*, and
    outstanding commands are cancelled. An unconfirmed end makes the grant
    *uncertain*. The incident goes to *deciding*;
  - **Abandon:** only with no grant, or with every grant *closed*. With an
    active grant it means Stop first. The deterministic checks still run,
    and the result is recorded as *abandoned*;
  - **Desk restart:** state reloads from durable records. A *requested*
    grant is reconciled with `grant-status`, an *active* grant without a
    *granted* incident is closed, and outstanding commands follow 14.5's
    lost-answer rules;
  - **The host lock** is held from the first mutating phase until
    resolution. It is released only when every grant is *closed*, no
    command's outcome is unknown, and the final checks have run. Otherwise
    the host stays quarantined, holding the lock, until the owner's recovery
    decision (15.2.5);
  - **A second grant** may follow a *closed* one. It needs a new plan, a new
    approval with 15.4.1's statement shown again, a new B2 and a new grant
    id. It is never opened while an earlier grant is *closing* or
    *uncertain*, and requests of the earlier grant are refused by its id.

The section is now DESIGN.md lines 17400 to 18330.
