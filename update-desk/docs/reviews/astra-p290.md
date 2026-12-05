# GPT-6 Astra review P290: Part 2's contract on a stock Debian 13 host (design follow-up)

- **Review:** GPT-6 Astra, round P290 (2026-11-16), in its own worktree,
  at `79f8f65`: a follow-up to P288. The question was whether P288's
  first profile can pass a stock Debian 13 server. The test VM, a clone
  of the official cloud image, ships `polkitd` and the unmasked generic
  `user@.service`, and a host that fails Part 2 makes its system items
  monitor-only. Code and docs read only; the VM facts were the
  coordinator's (read-only).
- **Verdict:** **stock Debian 13 support becomes a requirement.**
  - **Polkit stays:** exact stock rule fixtures, plus a product rule that
    denies every action to Pi's identity, after a transition that retires
    old Pi subjects and starts a fresh authority.
  - **The generic template stays:** every spelling that resolves to the
    control UID is masked, within a complete recognition rule.
  - **Decision 69's conservative sudo rule is kept.**
  - **Stock compatibility rules** are added for PAM, NSS, systemd, SSH,
    usrmerge and sessions.
  - **A documented sudo prerequisite** is needed for a netinst installed
    without it.

  The estimate is four to six more rounds. It also notes a privacy item
  in REQUIREMENTS.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`79f8f65`.

---

## Part 1 — Review text (P290)

> **P290: accept stock Debian 13 support as a requirement.** A bounded alternative exists for both polkit and the generic user-manager template. Keep decision 69’s conservative sudo rule.
>
> Reviewed at `79f8f65`, including P288 (`update-desk/docs/reviews/astra-p288.md`), P264/P266, requirements, plan, and relevant account/install/dispatch code. No edits, builds, tests, commits, pushes, or host operations. The VM facts below are the coordinator’s supplied evidence, not observations I independently reproduced.
>
> **1. Polkit — supporting the stated stock configuration is required; arbitrary policies remain optional.**
>
> My recommended bounded alternative is **exact stock rule fixtures plus a product-installed rule denying every polkit action to Pi’s dedicated identity**, with an explicit transition that retires existing authorization. This avoids interpreting the privileges of each installed action.
>
> Proposed rule wording:
>
> > A supported host may have polkit installed, running and D-Bus-activatable. The profile identifies the supported authority implementation, its complete rule-loading paths, and exact versioned fixtures for the stock rules and product denial rule. The product rule must return unconditional denial for every action whose authenticated subject resolves to Pi’s dedicated numeric identity, before any rule can grant that subject authorization.
> >
> > Pi’s identity must have an unambiguous, checked local name-to-UID mapping. Shared-UID identities are refused. Every effective rule directory and its ordering must match the profile; additional or modified rules, legacy `.pkla` authority or compatibility loaders, alternate authority implementations, unreadable evidence, and unsupported dependencies refuse admission.
> >
> > Before first admission or re-establishment of this configuration, installation prevents new Pi execution, retires all pre-existing Pi sessions and processes, and establishes a fresh supported polkit authority process after installing the checked policy. Admission requires evidence that the old authority and its outstanding authentication transactions are gone and that the new authority loaded the checked policy. A configuration reload alone is insufficient.
> >
> > Subsequent pre-start checks verify the identity, policy, authority state and session restrictions. Missing transition evidence or unexplained Pi subjects refuse execution. Administrators must not use Pi’s identity for administrative sessions or authenticate privileged operations on its behalf.
>
> A verified equivalent cache-revocation mechanism could replace the fresh authority process later; **that alternative is optional**, not needed for this profile.
>
> There is an important implementation detail: in [upstream polkit 126](https://github.com/polkit-org/polkit/blob/126/src/polkitbackend/polkitbackendinteractiveauthority.c#L1171), the temporary-authorization lookup follows rule evaluation and can authorize a subject even when the rule returned denial. Consequently, **installing a deny rule does not itself revoke existing authorization**. The supported Debian build must be checked and exercised; upstream source inspection is not VM acceptance evidence.
>
> Disposition of the suggested restrictions:
>
> | Restriction | Decision |
> |---|---|
> | Exact versioned rule-directory fixtures; refuse other rules and legacy authority | **Required for this bounded profile**, including the product rule and all effective loading paths. Filenames or package ownership alone are insufficient. |
> | Pi belongs to no administrator group named by the accepted admin rule | **Retain as required.** Check primary, supplementary and retained process groups. It does not, by itself, prevent an administrator authenticating for Pi. |
> | No local active or seat-bound Pi session | **Retain as required for the first profile.** It simplifies the dedicated-account contract, but does not close remote-session caching. Other users’ seats need not be prohibited. |
> | Retirement of pre-existing Pi sessions | **Required**, including remote SSH, user managers, authentication agents, detached descendants and associated bus connections. Merely deleting a logind record is insufficient. |
>
> P264-C2 then has these explicit dispositions:
>
> - **Existing polkit authorization:** retire its subjects and establish the fresh authority generation before admission. Denial or lack of a seat alone does not close it.
> - **An authentication conversation already in flight:** retire the agent/requesting subjects and old authority; otherwise refuse.
> - **New authorization:** the unconditional Pi denial prevents a challenge or grant, regardless of `allow_any`, `allow_active`, `auth_self`, or administrator-group defaults. Test implied-action authorization too: the denial must cover **all** actions.
> - **Sudo timestamp reuse:** refuse every effective sudo grant, retire old Pi processes, and remove supported Pi timestamp state during transition. A timestamp does not replace a positive sudo policy grant; retained privileged processes are a separate retirement concern.
> - **Taking over another session with the same UID:** shared identity is refused; surviving unexplained subjects prevent admission.
> - **Historical privileged compromise:** remains P288’s explicit limit. Retirement does not establish recovery from an earlier root compromise.
>
> The two supplied stock rules can therefore remain. The `systemd-network` exception must not resolve to Pi’s UID. The eleven action files do not require an action-by-action privilege classifier under unconditional denial.
>
> **Required evidence:** a real-polkit VM test that first creates a retained authorization for a remote Pi subject, demonstrates the transition, and verifies denial afterward. Include an in-flight authentication case, process and D-Bus subjects, implication, all session classes, daemon activation after reboot, altered/extra rules, legacy authority and failure injection. Verify that another account’s normal polkit behavior and Pi’s ordinary SSH/user-manager execution still work.
>
> Without the product denial, exact stock rule fixtures, nonmembership in `sudo`, and no local seat are **not a complete admission rule**: action defaults, polkit authentication and cached subjects still need analysis. Supporting that alternative is optional.
>
> Because polkit now remains available, amend P288’s section 5 explicitly:
>
> > Polkit authorization is checked for Pi’s dedicated identity. Enrolled accounts’ polkit authority is not inventoried by decision 69. “No listed trigger found” does not establish that an enrolled account cannot obtain administrative authority.
>
> That scope must accompany the recorded limits.
>
> **2. C4 — stock generic `user@.service` support is required.**
>
> **Yes: masking every concrete spelling is sufficient within a complete, fixed recognition rule.** It is not sufficient merely to create several symlinks and scan dependency text.
>
> Proposed rule wording:
>
> > After installation, a supported stock Debian 13 host retains its unmasked generic `user@.service`. The profile accepts its exact reviewed template and stock dependencies.
> >
> > Installation retires every existing control-UID user manager and its descendants, disables control-identity lingering, and persistently masks every concrete instance name that the supported systemd/NSS combination can resolve to the control UID: the canonical numeric UID, the control account name, and every local name alias.
> >
> > Recognition covers the effective unit search path, instance and template drop-ins, aliases, generated and transient units, loaded state and pending activation. Dependencies or overrides targeting control-manager instances are refused. Unsupported ways of resolving or activating a control manager refuse admission; absence of a textual `User=<control>` occurrence is not evidence of safety.
> >
> > After daemon reload, every protected spelling must resolve to the intended persistent mask. Installation must neither mask the generic template nor disable permitted accounts’ user managers. Subsequent checks recompute the identity/alias set and refuse stale coverage.
>
> The finite spelling argument is realistic: [systemd v257’s UID parser](https://github.com/systemd/systemd/blob/v257/src/basic/user-util.c#L49) rejects signs, leading zeroes and whitespace, then user lookup can fall back to a name. Therefore local name aliases must still be considered. The supported build’s parsing, specifier and unit-name behavior must be established, not approximated with a project regex.
>
> “Unsupported activation forms refused” must mean the host is refused when such a relevant form is present or unresolved. It cannot mean the checker ignores it.
>
> **Required evidence:**
>
> - Numeric, named and additional local-alias instances cannot start a control manager.
> - The original P264 case—a dependency on the named instance while only the numeric instance is masked—fails admission.
> - Instance aliases, template/instance overrides, generated/transient references, pending jobs, retained managers and incomplete reloads fail or are demonstrably retired.
> - A newly added UID alias invalidates the previous result.
> - Pi and an eligible enrolled account can start/restart user managers; real control SSH remains usable.
> - The same holds after reboot.
>
> The current installer still enables lingering through its account loop in bundle.rs (`update-desk/crates/ud-root-proto/src/bundle.rs:1264`). Part 2 must remove the control identity from that behavior and retire existing control lingering.
>
> A runtime guard in the template is **optional**, not required if the finite recognition and masks above are established.
>
> **3. Decision 69 — retain the conservative sudo rule, required.**
>
> Proposed wording:
>
> > Any positive effective sudo permission makes an enrolled identity watch-only, including password-required, command-limited and non-root RunAs permissions. Apply this decision to its numeric identity and aliases before every execution route, including queued and recovered work. Unknown or incompletely resolved sudo policy also makes the identity watch-only. Password availability, timestamps and command safety are not analysed.
>
> **There is no nontrivial password-required sudo admission I would accept under the requested “no per-configuration analysis” constraint.** Password-required is not equivalent to unavailable authority.
>
> Distinguish the outcomes:
>
> - An enrolled cloud login in `sudo`: **that identity’s items are watch-only**.
> - Pi’s dedicated identity has an effective sudo grant: **host system-item separation fails**.
> - The dedicated control identity’s fixed wrapper grant: assessed under the trusted control-channel contract; it is not an enrolled-user execution exception.
>
> Thus the ordinary administrator login does not, by its existence or group membership, disable system updates.
>
> **Required evidence:** password-required and NOPASSWD rules produce the same watch-only result; cover group rules, aliases, includes, command-limited rules, stale timestamps, unknown policy and changes after enqueue. Verify zero candidate-account logins, including checker probes and recovery polling. A system-item run under a clean Pi identity must remain eligible on the same host.
>
> **4. Other stock-Debian compatibility requirements and remaining refusals.**
>
> Beyond polkit and the template, I cannot identify another *unconditional* Part 2 failure from the supplied VM facts. P288 leaves several recognition details unspecified, however. The following must be explicit before claiming cloud-image/netinst support.
>
> | Area | Exact rule wording and disposition | Required evidence |
> |---|---|---|
> | PAM | **Required:** “Accept versioned stock Debian SSH, `systemd-user`, applicable identity-switching stacks and their complete dependencies, including the stock success-jump/`pam_permit` sequence. Unknown or altered forms refuse.” Polkit PAM is not the barrier protecting Pi under unconditional denial. | Positive cloud/netinst fixtures and actual SSH/manager sessions; negatives for reordered controls, additional includes, permissive authentication and `pam_group`. |
> | NSS | **Required:** “Accept reviewed stock local-resolution forms, including `files systemd` where present and the supported fallback when `initgroups` is omitted. Establish resolution and actual credentials for the protected identities; do not require every host’s NSS configuration to be literally files-only.” Additional identity/group providers or unresolved augmentation remain refused. | Stock variants; explicit `initgroups: sss`; identity aliases; retained supplementary groups; supported systemd/userdb dependencies. Merely accepting the line `files systemd` is insufficient. |
> | Stock systemd infrastructure | **Required:** “Stock runtime-directory, session and generator machinery may remain when recognized and unable to restore control-manager execution. Refusal concerns unsupported relevant activation, not the mere presence of generators, root services or generic templates.” | Positive stock boot/session graph; negative control-targeting generated unit, drop-in and transient unit. |
> | SSH defaults and cloud includes | **Required:** “Recognize supported stock/cloud SSH configuration forms and effective settings for the dedicated accounts. Pi’s password and non-product authentication paths are disabled; product key login works.” Other accounts’ password login need not be globally disabled. | Actual cloud and netinst key logins; unsupported `Match`, authentication hooks or alternate authorized-key dependencies refuse. |
> | Standard filesystem aliases | **Required:** “Recognize exact trusted usrmerge and shell symlink chains used by the supported Debian profile. Refuse writable, redirected or unknown chains.” A blanket no-symlink rule must not reject stock executable dependencies such as `/bin/sh`. | Stock paths pass; redirected or writable dependencies fail. |
> | Other users’ sessions, cron and services | **Required:** “Retire control persistence and unacceptable Pi state; do not reject unrelated stock services or administrator sessions merely because they exist.” | Clean stock background services pass; seeded control persistence and stale Pi credentials do not. |
> | ACLs and unusual storage | **Keep refused** where P288/Part 1 requires refusal: extended ACLs on protected resources, unsupported mounts/layouts and unreadable evidence. Supporting them is **optional**. These are not universal stock defaults. | Ordinary supported ext4 layout passes; relevant ACL/mount negatives refuse precisely. |
>
> There is also an installation prerequisite outside P288’s new profile: **a netinst configured with a root password may lack sudo**. The existing bundle requires `visudo` and `/etc/sudoers.d`. Document and provide a supported prerequisite installation path; missing sudo must not become a misleading “identity separation” diagnosis. Expanding Part 2 into a general package-bootstrap system is unnecessary.
>
> The acceptance target should say:
>
> > The declared Debian 13 cloud and netinst baseline configurations, with documented product prerequisites installed, pass after the install script without removing stock polkit or masking the generic user-manager template. Unsupported customization still refuses with the precise reason.
>
> Fixture tests must cover both baseline families; disposable-VM evidence must establish the real authorization/session behavior. This is a finite compatibility requirement, not a promise that every configuration called “Debian 13” passes.
>
> **Estimate and privacy.**
>
> I would budget **four to six further rounds after P290**, versus P288’s three to five: one–two plan/profile rounds and three–four implementation/evidence rounds. The extra allowance is for real cached-authorization and stock-activation evidence. No general PAM, polkit or systemd interpreter is required.
>
> I found current owner-specific operational material in REQUIREMENTS.md (`update-desk/docs/REQUIREMENTS.md:237`): the named personal provider-account testing arrangement, alongside owner-specific test-environment and private-edge reuse instructions elsewhere in that file. These warrant release sanitization into generic public requirements and external private test instructions. No credentials or private host addresses were found in the project passages examined. P266’s previously recorded history-sanitization obligation remains open; this was not a repository-wide or Git-history privacy audit.

---

## Part 2 — Responses

- **The REQUIREMENTS privacy item** joins the release sanitisation queued
  from P266. That queue already covers Git history, and the public push
  waits for the owner.
- **The rest** (Opus 5.5, 2026-11-16, design only): PLAN Task 28b's
  item *Part 2: Pi's commands move* follows this review where it amends
  P288.
  - **Quoted word for word:** the rules for polkit, for the template and
    for sudo, the compatibility rows, the polkit scope sentence that goes
    with the limits, and the baseline acceptance target.
  - **Each evidence bullet** is named in VM stages E3 and E4, and the
    fixture families come from a read-only capture of both baselines
    (VM-0).
  - **The sudo prerequisite** is a refusal that names the documented
    installation, and nothing changes.
  - **Points this review left open** were ruled on in review P291: Q4
    (the loaded-policy evidence, now P291-C6's), Q5 (UID aliases are
    refused, which narrows this review's "every local name alias" masks
    to the numeric and named spellings) and Q8 (the documented
    prerequisite procedure). The revised plan writes each into its
    sections.
