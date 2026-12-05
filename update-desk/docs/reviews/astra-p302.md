# GPT-6 Astra review P302: identity on hosts without a root wrapper (design)

- **Review:** GPT-6 Astra, round P302 (2026-11-16), in its own worktree,
  at `5ad2243`. This is a design round on P301-C1, which found that
  wrapperless identity evidence can be forged through the control login.
  The coordinator found that the ordinary Mac setup uses one SSH login
  that also owns Homebrew. The identity rule from P298-C5 would therefore
  refuse the very case decision 76 exists for. Docs and code read only.
- **Verdict:** **shape (c).** On a declared wrapperless host, the item's
  account may be the transport login.
  - **Evidence:** every reading through that login is account evidence
    that Pi may influence, and is labelled so even with the setting off.
    Configured root and Pi identities, and reported UID 0 or Pi-UID
    collisions, are refused. The contract accepts explicitly that an
    actual UID 0 or a hidden Pi alias cannot be excluded absolutely
    without a trusted channel.
  - **Texts:** exact replacement texts are given for P297, decision 76
    and PLAN Batch 1 (1b), together with the labels.
  - **Batch 1 split:** accepted, conditionally. Batch 1a may be accepted
    on its own once P301-C2 and C3 are fixed and reviewed, and Batch 2
    then depends on 1a only. Batch 1b stays open and unused.
- **Responses:** the coordinator adopts shape (c), the replacement texts
  and the split. They are recorded with the fix (Part 2).

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`5ad2243`.

---

## Part 1 — Review text (P302)

> **P302 ruling: choose (c), with explicit evidence limits. Permit the transport login for wrapperless user-level work. Accept Batch 1a separately once P301-C2/C3 are fixed and independently reviewed; keep 1b open and inactive.**
>
> Reviewed HEAD `5ad224365224f085f0bd34978f26004803a618f8`. No edits, tests, commits, pushes or real-host operations. The worktree remains clean.
>
> 1. **Facts verified, with two corrections**
>
>    The ordinary single-login path is real: `login_for` (`update-desk/crates/ud-exec/src/commands.rs:352`) selects the transport login when it matches the item account; `with_accounts` (`update-desk/crates/ud-core/src/hosts.rs:236`) forbids duplicating it as a per-user login. The Mac monitoring fixture (`update-desk/crates/ud-adapters/tests/runner.rs:858`) uses one `owner` login.
>
>    **Correction:** the wrapper does not supply the `dedicated` designation. `capability::probe` (`update-desk/crates/ud-adapters/src/capability.rs:399`) marks the transport login as dedicated independently of wrapper availability. `control_login` requires that stored designation, but it does not itself establish a protected root channel.
>
>    The new `resolve_identity`/`permission` model (`update-desk/crates/ud-core/src/admission.rs:572`) conflicts with the ordinary setup: it requires a per-user enrolment and rejects control-name or control-UID equality. **This is a latent activation regression**, not evidence that today’s unwired model already disables Mac updates.
>
>    Decision 61 is a useful analogy, but it resolved the local conflict by giving the desk its own account. It did not waive protection of the desk’s state.
>
> 2. **What the collision rule protects, and why (c)**
>
>    Without a root wrapper, the transport account still carries the integrity of monitoring, helper execution and checker inputs: installed versions, ownership reports, discovery facts, backup/restore reports and verification samples. Sharing its UID lets Pi alter startup files, hooks and helpers and forge subsequent readings—including “fixed” metadata reads.
>
>    Thus, dropping the collision rule sacrifices an evidence boundary even though there is no wrapper key to protect. A deterministic checker can reproducibly validate forged input; deterministic processing does not authenticate its source.
>
>    **Choose (c)** because it supports the required single-login Homebrew workflow and states that loss honestly:
>
>    - An owner declaration under (a) supplies an assumption, not a technical proof, and cannot make the ordinary same-account setup distinct.
>    - A baseline under (b) can document an initial state. It cannot preserve trustworthy readings after Pi gains the transport account’s authority.
>    - In-band probes through that account cannot establish the distinction against an adversary that controls the channel.
>
>    This does **not** grant authority over the desk or other hosts. Desk-held credentials, policy revisions, owner authorization, host bindings and trusted upstream checks remain outside this exception. Remote output must not authorize actions, alter those bindings or become trusted input for another host. The existing SSH options (`update-desk/crates/ud-adapters/src/transport/ssh.rs:16`) disable agent forwarding and connection forwarding.
>
>    However, credentials or reachable services already available to the remote account remain within its ordinary authority. **Do not claim cross-host containment from this exception.** A label cannot protect credentials deliberately exposed to that account.
>
> 3. **Exact replacement contract and labels**
>
>    Replace P297’s sentence beginning “It grants no permission…” with:
>
>    > On an explicitly declared remote wrapperless host, the item’s enrolled account may be the SSH transport login or share its UID. Here the transport login is not a protected control-evidence channel. Every reading obtained through that login—including monitoring, discovery, identity reports, checker inputs and verification—is account-supplied evidence that Pi may influence, whether or not the reading itself executes Pi-selected code. Derived results retain that classification. The exception does not establish numeric identity, UID-alias separation, absence of administrative authority, or independent correctness. It does not permit system-item execution, execution on the desk’s own machine, or bypass of owner authorization, enrolment bindings, credential boundaries or operation-specific gates. Checked-wrapper identity and collision rules remain unchanged.
>
>    Replace decision 76’s identity clause—“the account must be a resolved, non-root identity apart from the control account and Pi”—and its adjoining execution/label wording with:
>
>    > User-level work runs as an explicitly bound enrolled login, which may be the host card’s transport login without a duplicate per-user enrolment. The intended account must be non-root and must not be Pi’s dedicated system-execution identity. The desk refuses configured root or Pi identities, reported UID 0 or Pi-UID collisions, and missing, ambiguous or contradictory identity reports. Reports acquired through a wrapperless login remain unverified account evidence: passing these consistency checks does not establish the actual UID or exclude hidden aliases. Equality with the transport login is permitted and is not an invalid enrolment in this mode. Every reading through that login and every result derived from it retains the wrapperless account-evidence label.
>
>    Replace PLAN Batch 1’s P298-C5 identity-path paragraph with:
>
>    > **1b — Wrapperless account binding and evidence classification.** Model checked-wrapper identity separately from wrapperless reported identity. The latter carries its acquisition source and unverified status and must never produce a checked identity or admission pass. Permit an explicit item, discovery or inventory binding to the host card’s transport login, without requiring that login in `HostSpec.accounts`. Preserve enrolment, destination, host-key, credential, configuration and policy-revision bindings. Refuse configured root/Pi identities and reported forbidden, missing, ambiguous or contradictory identities; permit transport-name/UID equality. Persist the evidence classification for all readings through the wrapperless transport login and their derived results, including monitoring without an update click. Historical evidence is never upgraded by later checks or settings changes. Execution remains inactive until Batch 4 integrates and reviews every route.
>
>    Required negatives include forged distinct-UID output: it may pass a consistency check, but must **never** acquire checked-identity or independent-evidence status. Include the ordinary single-login Mac case.
>
>    Use these exact visible labels:
>
>    > **Admission and numeric identity not independently checked — owner enabled wrapperless user-level work. This account may have administrative authority.**
>
>    > **Account evidence — readings through this host’s transport login may be influenced by Pi. They are not independent proof of identity or correctness.**
>
>    The second label applies to affected monitoring readings even when the execution setting is off. Show both where the exception authorizes work. Preserve the existing additional labels:
>
>    > **System-item control separation not established. System items are monitor-only.**
>
>    > **On the account’s own evidence, not confirmed as root.**
>
>    Persist the relevant policy revision and observation/execution time. Do not invent a checked profile or identity-verification timestamp. Turning the setting off blocks further account execution; it does not restore trust in previously affected readings.
>
> 4. **What remains refused—and what cannot be proved**
>
>    **Always refuse at the policy boundary:** system-item execution under this exception; local-host execution under Part 2; configured root or dedicated-Pi targets; unbound accounts; invalid or changed bindings; missing required identity reports; withdrawal; and expected-wrapper failure masquerading as wrapperless operation. Owner Update authorization, backup/restore gates and separate reboot/removal approval remain required.
>
>    **UID 0:** reject a root target and any report identifying UID 0. Without a trusted channel, a nonzero report cannot prove the actual account is non-root.
>
>    **Dedicated Pi identity:** reject its configured name and any reported UID alias. A forged report cannot prove absence of an alias. A host without that identity need not create one merely to use the exception; reported absence is not trusted proof.
>
>    Consequently, **absolute exclusion of actual UID 0 or an undisclosed Pi-UID alias is not a guarantee this shape can offer**. That limitation must be accepted explicitly in the amended contract. If absolute exclusion remains mandatory, a trusted external identity/enforcement mechanism is required; an owner declaration or pre-Pi observation alone is insufficient.
>
> 5. **Batch 1 split: yes, conditionally**
>
>    Amend P299’s dependency to **accepted Batch 1a**, comprising the profile, sealed reply, validation, result persistence, presentation, checked admission and disabled gate.
>
>    Acceptance requires reviewed evidence that:
>
>    - **C2:** Part 1 failure preserves the durable diagnostic result without fabricating Part 1 success; independently valid account evidence can survive when activation later permits it.
>    - **C3:** account-evidence currentness is checked independently of the system outcome, including refused results.
>    - Production persistence and presentation still cannot establish a pass or effective account admission while the gate is disabled.
>    - Batch 2 retains the negatives proving failed, partial, stale or unsupported wrapper replies cannot activate the exception.
>
>    Batch 1b remains expressly unaccepted and unused by execution routes. Its rework must not weaken checked-wrapper admission. This permits Batch 2 development; it does not authorize activation, deployment or real-host testing. **At this HEAD, C2/C3 remain present, so 1a is not yet accepted.**
>
> 6. **Private operational material**
>
>    Existing release-sanitization obligations remain: workstation-specific policy paths in AGENTS.md (`AGENTS.md:3`), owner-specific deployment arrangements in REQUIREMENTS (`update-desk/docs/REQUIREMENTS.md:138`), and provider-account/testing arrangements there (`update-desk/docs/REQUIREMENTS.md:237`). The cited Mac fixtures use synthetic names and documentation domains. I noticed no additional private operational material in the reviewed passages; this was not a repository-history or secret audit.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. The coordinator adopted shape (c), the replacement
texts and the split. Recorded in PLAN Task 28b Part 2, Batch 1's *As
built (the P301 and P302 fixes)*:
- **Texts:** the P297 sentence is replaced in PLAN's quoted amendment and
  quoted in DESIGN row 76, with decision 76's identity clause; the 1b
  paragraph replaces PLAN's P298-C5 paragraph. All are verbatim.
- **Model:** checked-wrapper identities (`CheckedId`, from a sealed result
  only) apart from wrapperless reports (`ReportedIdentity`, carrying their
  login, never verified); the transport login may be the item's account
  without a duplicate per-user enrolment; configured root or Pi
  identities, reported UID 0 or Pi-UID collisions, and missing, ambiguous
  or contradictory reports refuse. The control-collision rule for the
  wrapperless branch is removed; checked-wrapper rules are unchanged.
- **Labels:** both of §3's labels exactly, with the two kept ones; every
  reading the monitoring runner takes through a declared wrapperless
  host's transport login is classified durably, with the policy revision,
  the setting on or off.
- **Negatives:** a forged distinct-UID report passes the consistency
  checks and never admits as checked; the single-login Mac case is
  permitted and labelled; a failed, partial, stale or unsupported wrapper
  reply still never activates the exception.
- **Split:** Batch 1a and 1b are recorded apart; 1b stays unaccepted and
  unused by execution routes.
