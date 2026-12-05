# GPT-6 Astra review P266: the bound of Task 28b's separation claim

- **Review:** GPT-6 Astra, round P266 (2026-11-15), in its own worktree,
  at `97264e6`. A structural question, not a case review: after plan
  findings stopped converging over P261, P263 and P264, the coordinator
  asked what the smallest sound and checkable separation claim is, with
  candidate bounds (a) the dedicated Pi account only, (b) grants made to
  Pi's accounts only, with host-wide escalation a recorded limit, and
  (c) a narrow supported host profile. Nothing was compiled or run.
- **Recommendation:** adopt (a) plus an amended (b), reported as a
  scoped result. Enrolled user accounts' privilege inventory is
  withdrawn from Part 2; P264-C3, C4 and C5 (for Pi's own account) still
  need work; C6, C7 and C8 become recorded limits; C2 still needs work
  for Pi's own account. D22's watch-only alternative is a weaker
  guarantee only. Estimated four to five further rounds.
- **Private material:** Astra flagged a user-specific account preference
  in `docs/REQUIREMENTS.md`; it was removed in `83922e3`. It remains in
  earlier Git history, which release preparation must sanitise.
- **Responses:** the owner's decision on the bound and on D22, then the
  rewritten Part 2 contract (PLAN Task 28b).

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths.

---

## Part 1 — Review text (P266)

> **Recommendation:** adopt **(a) plus an amended (b)**: a checkable separation of the product's execution and control identities, conditional on a trusted host. Stop treating Part 2 as certification that Pi cannot reach root anywhere on Linux. Keep C4 and effective-identity checks; present D22's watch-only alternative as a weaker guarantee.
>
> Reviewed at `97264e6`. No files were edited, committed or built; no tests were run.
>
> **1. The smallest claim I would accept**
>
> > On a host satisfying the documented trust assumptions and supported account-policy checks, Pi-chosen system-item code runs as the dedicated Pi identity, never as the desk's control identity. That identity cannot modify the checked control-channel assets or obtain control/root authority through the supported account-policy mechanisms. The desk's verification executes independently of that code. This is not an assessment of every privilege-escalation route on the host.
>
> That fits the purpose of `update-desk/docs/DESIGN.md:5251`: preventing Pi from occupying the channel carrying the desk's checks.
>
> The finite acceptance contract should cover:
>
> - Actual UIDs, primary/supplementary groups and relevant process credentials—not account names alone.
> - Explicitly supported sudo, authentication and authorization policies, refusing unknown forms **within those checked mechanisms**.
> - Control credentials, startup files, helper inputs, processes and persistence, including retirement of earlier Pi-controlled control-account state.
> - Every product execution path: exploration, card-selected executable readers, resumed work and descendants must not reintroduce Pi-chosen execution under control.
> - Installation and pre-start checks, with explicit assumptions about subsequent administrator changes. A successful preflight is not continuous enforcement.
>
> Candidate judgments:
>
> | Bound | Judgment |
> |---|---|
> | **(a)** | **Accept with amendments.** Restrict the claim to the dedicated Pi identity, including its descendants and persistence. "During system-item runs" must not excuse control-account execution elsewhere. Enrolled user-account runs are outside this protection, but their effects can invalidate later system-item verification. |
> | **(b)** | **Accept with amendments; preferred.** Define exactly which authority mechanisms and protected resources are checked. Check effective grants, including group-based and general rules applying to Pi—not merely rules spelling its username. Unknown checked policy refuses. Do not claim that this discovers every grant made through arbitrary installed software. Ambient host vulnerabilities and unsafe privileged services are explicit environmental limits. |
> | **(c)** | **Accept as a conservative support policy, not as proof of universal isolation.** A versioned, enumerated profile can simplify testing and reject unsupported hosts. But "no polkit/container daemons/network setuid mounts" alone does not close all routes through arbitrary privileged programs or administrator automation. It still needs trust assumptions and maintained admission checks. I would not require this host-wide restriction for the narrower claim. |
> | **(d)** | **Use a scoped result:** "system-item control separation checks passed," with the profile/version and limits. Avoid an unqualified host-wide "separated" assertion. |
>
> A critical amendment to (a): **root authority is not confined to the user item that exposed it.** Pi acting through a root-capable enrolled account can alter the wrapper, obtain its key or persist interference with later system runs. Ending that item does not restore independence.
>
> The existing user-evidence limitation is narrower: `update-desk/docs/DESIGN.md:13732` assumes the account cannot reach root's files or the desk, and then explains forgery of that account's evidence. Allowing root-capable user execution therefore needs an explicit threat-model amendment; row 48 does not already settle that consequence.
>
> Unlike W-M3's bounded family of filesystem operations, arbitrary host privilege reachability has no similarly small inventory. Convergence comes from bounding the claim and its assumptions.
>
> **2. Disposition of P264-C2 through C8**
>
> These are scope dispositions, not claims that existing findings have been fixed. The findings begin at `update-desk/docs/reviews/astra-p264.md:45`.
>
> | Finding | Under preferred (a) + amended (b) | What (c) changes |
> |---|---|---|
> | **C2 — cached remote-session authorization** | **Falls outside the claim for enrolled users**, whose full account authority is acknowledged. **Still requires work for the dedicated Pi identity:** it must not share an identity with privileged authenticated sessions. Merely allowing remote sessions remains insufficient. | No polkit removes that branch, but does not remove sudo-session reuse. The profile must address the dedicated identity's sessions. |
> | **C3 — contradictory stock PAM acceptance** | **Still requires work wherever PAM recognition remains.** Specify exact accepted forms and positive stock fixtures. Remove enrolled-user authentication analysis if that authority is explicitly outside scope. | Stock PAM still needs a correct recognizer. No polkit can eliminate the polkit-specific stack. |
> | **C4 — named control user-manager instance** | **Still requires work.** This directly concerns the protected control identity and retirement of its execution paths. Cover accepted instance spellings/UID aliases, or reject the relevant activation configuration. | Still required unless the profile structurally prevents all such activation. A numeric mask alone does not. |
> | **C5 — effective groups and ACLs** | **Still requires work for the dedicated Pi identity.** Establish its actual execution credentials and apply them to protected resources and supported grants, including group ACLs. The enrolled-user privilege inventory falls away. | Files-only NSS simplifies this; it does not itself establish retained process groups or eliminate login-time changes. |
> | **C6 — alternate privileged-daemon endpoints** | **Unauthenticated host-wide endpoints become a recorded limit.** Known account-specific grants remain subject to the supported checks. Do not retain a claim that inspecting canonical socket paths establishes absence of daemon authority. | A verified daemon-free profile excludes the examples; checking only standard unit/socket names is insufficient to establish that profile. |
> | **C7 — privileged executables on nonlocal filesystems** | **Becomes a recorded host-hardening limit.** Remove the claim that the local scan proves absence of executable privilege. Any manifest retained as a security predicate still needs correct ownership, setid and capability checks. | Requires verifying the stated mount restrictions; unsupported effective privileged mounts refuse. |
> | **C8 — shared executable inputs reaching a flagged account** | **Becomes an explicit indirect-authority limit**, unless the product claims protection against that route. Watch-only removes direct execution as the flagged identity; it does not establish isolation from that identity. | The example restrictions in (c) do not solve shared-input trust. Additional enforced isolation would still be needed for the stronger claim. |
>
> The expansion to every enrolled identity is explicit at `update-desk/docs/reviews/astra-p263.md:296`. That is the scope I recommend withdrawing.
>
> **3. D22: honest owner options**
>
> The pending alternatives are at `update-desk/docs/reviews/astra-p263.md:334`.
>
> - **Allow that account's updates with its full authority.** Say explicitly that Pi may obtain root and bypass the wrapper's command restrictions, including removal/reboot restrictions. Independent verification on that host is conditional on Pi not compromising the privileged verifier. "The user item has weaker evidence" alone understates this choice.
> - **Make that account's items watch-only.** This meaningfully removes a direct route. Admission must cover the effective identity, aliases, all execution paths and queued/recovered work. It provides **no direct execution as the flagged account**, not "Pi cannot acquire its authority."
> - **Change the execution environment or decline automatic updates.** Move the items to a suitably restricted account/environment, remove incompatible authority, or retain conservative host refusal. Merely deleting one sudo entry does not certify that every indirect route disappeared.
>
> **C8 is worth pursuing only as the second, weaker guarantee.** I would not expand Part 2 into proving that every permitted account cannot influence every executable, configuration or credential trusted by a privileged user.
>
> If root-capable user execution is allowed, subsequent wrapper probes cannot prove the host was not compromised: they consult the same trust domain. A stronger assurance requires an independently trusted recovery or verification basis.
>
> **4. Expected review cost**
>
> With the scope and D22 decision fixed, I would budget **two further plan rounds**: one rewritten contract review and one closure check. For implementation plus real-SSH/VM evidence, budget **another two to three rounds**—roughly **four to five total**. This is an estimate, not a guarantee; it excludes unrelated Part 1 repairs and Part 3.
>
> **Private material:** I found a user-specific provider-account routing preference in public `update-desk/docs/REQUIREMENTS.md:11`, which belongs outside the public project. No private host addresses, credentials, SSH identities or production state appeared in the project passages reviewed. This was not a repository-wide privacy audit.

---

## Part 2 — Responses

_To be added once the owner has decided the bound and D22._
