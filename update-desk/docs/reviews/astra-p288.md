# GPT-6 Astra review P288: Task 28b Part 2's acceptance contract (design, before code)

- **Review:** GPT-6 Astra, round P288 (2026-11-16), in its own worktree,
  at `65806fb`: a design round asking for Part 2's acceptance contract
  under decisions 69 and 70, before the plan is rewritten or any code is
  written. Code and docs read only; nothing was built or run.
- **Verdict:** **a proposed contract.** It sets out:
  - a declared actor model;
  - nine positive promises (A1 to A9), each with its acceptance test;
  - nine recorded limits shown with the result label;
  - minimal closures of P264-C2 to C5, which refuse unsupported forms
    rather than interpret them;
  - decision 69's admission rule, with its routes;
  - the plan work the contract makes unnecessary.

  Astra estimates three to five more rounds. Part 1's P270 acceptance
  stands.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`65806fb`.

---

## Part 1 — Review text (P288)

> **P288: I recommend the following acceptance contract.** It bounds Part 2 to checked identity and control-channel separation, with conservative refusal of unsupported configurations.
>
> Reviewed at **`65806fb`**, read-only. No edits, builds, tests, commits, pushes, or host operations were performed. This is a proposed contract, not acceptance of Part 2’s implementation. Part 1’s P270 acceptance remains intact.
>
> The governing decisions are DESIGN 69–70 (`update-desk/docs/DESIGN.md:5485`), interpreted consistently with P266 (`update-desk/docs/reviews/astra-p266.md`).
>
> **1. Actor model — required**
>
> | Actor | Declared authority and trust |
> |---|---|
> | Owner | Authorizes updates through the desk. Pi’s output supplies no authorization. Existing separate approvals for reboot and removal remain required. |
> | Host root and administrator | Trusted to establish the supported configuration, keep administrator credentials from Pi, and maintain that configuration after checks. They can replace binaries, change accounts, grant privileges, and invalidate the result. |
> | Trusted execution base | The kernel, SSH service, system manager, checked authentication components, desk, wrapper, and fixed helpers are trusted to enforce their documented behavior. Approved privileged operations and their package scripts remain privileged code; Part 2 does not sandbox root. |
> | Pi | Adversarial, including compromised model output, commands, descendants, background processes, and persistence running under Pi’s identity. It may modify everything that identity can modify, forge its command output, and deliberately exercise available privileges. |
> | Enrolled user execution | Pi receives that account’s ordinary authority when execution is admitted. Decision 69 blocks direct execution for flagged or unsupported identities; it does not establish isolation between all enrolled accounts. |
> | Other users and services | Their ordinary interaction with shared files is possible. Arbitrary privileged services and administrator automation are outside the finite checks except where explicitly named below. Their compromise or indirect delegation of authority is a recorded limit. |
>
> **Required:** Part 2 applies to supported **remote hosts**. Local execution on the desk’s machine remains Part 3 and receives no Part 2 success result.
>
> **Required:** Transition assumes the host has not already suffered privileged compromise. Retiring old control-account execution is required; proving historical absence of root compromise is not.
>
> **2. Finite positive promises and acceptance evidence — all required**
>
> The test names below describe proposed acceptance tests, not tests I ran or claim already exist.
>
> | ID | Positive product promise | Named test shape and required observations |
> |---|---|---|
> | A1 | Root produces an authenticated result for a versioned, finite check profile. The desk binds it to the host, installed wrapper, identities, configuration revision, and check time. Missing, unreadable, ambiguous, or unsupported evidence refuses execution. | **Unit/root-namespace — `separation_result_is_bound_and_complete`**: valid evidence passes; missing fields, wrong host/key/revision, unsupported profile, and unreadable inputs fail. An old Part 1 record alone never enables Part 2. |
> | A2 | Installation retires supported control-account execution and persistence, then rebuilds its trusted helper cache. It also retires pre-existing Pi processes/sessions whose credentials cannot be accepted. Failed or incomplete retirement leaves execution disabled. | **Root-namespace/VM — `transition_retires_old_execution`**: seeded processes, user managers, cron/at jobs, and a forged helper cannot survive as accepted control state. Failure injection prevents success. Real SSH remains usable afterward. |
> | A3 | Every product path dispatches Pi-selected system-item commands under the dedicated Pi identity. The control identity executes only fixed product operations with validated data arguments. | **Unit transport matrix/VM — `pi_execution_routes_use_the_pi_identity`**: exercise updates, exploration, trusted commands, executable readers, retries, and recovery. Observe actual process credentials. Each route moves or refuses; none falls back to control. Descendants retain the permitted identity. |
> | A4 | The dedicated Pi identity passes the explicitly supported identity, authentication, grant, and process-credential checks described below. | **Unit/root-namespace/VM — `pi_account_policy_refuses_unsupported_authority`**: accepted profile succeeds; effective sudo grants, unsupported authentication, cached-session cases, unexpected groups/capabilities, and unknown policy refuse before Pi execution. |
> | A5 | The checked control assets have the specified ownership, permissions, and trusted provenance, and Pi’s effective credentials fail attempts to modify them or read protected credentials. | **Root-namespace/VM — `pi_cannot_modify_checked_control_assets`**: attempt writes, replacements through parents, named-user/group ACL access, helper substitution, and control-process attachment. Observe kernel denial or pre-start refusal—not merely a printed permission description. |
> | A6 | Verification uses the trusted control/wrapper path and independently acquires the selected evidence. Unsupported executable readers are refused. | **Unit/root-namespace — `verification_does_not_accept_pi_execution_output`**: forged Pi output and altered Pi-local evidence do not establish success; fixed metadata reads still work; unsupported readers cause no executable launch. |
> | A7 | Decision 69 admission applies to resolved identities across every execution route, including queued and recovered work. | **Unit/VM — `watch_only_blocks_every_identity_route`**: a flagged account, its UID alias, and an account newly flagged after enqueue cause zero launches/logins as that identity. Cover the routes listed in section 5. |
> | A8 | The desk repeats applicable checks immediately before starting work, binds execution to the checked identity, and withdraws eligibility when checks fail. Existing click, signing, expiry, cancellation, and reconciliation gates remain effective. | **Unit/root-namespace/VM — `prestart_failure_prevents_dispatch`**: change checked state between enrolment and start; observe refusal before dispatch. Exercise restart and stale queued work. No fallback identity, fresh authorization, or renewed deadline is synthesized. |
> | A9 | The product displays the exact scoped result and its limits, with profile and observation time. | **Unit presentation tests — `scoped_result_displays_its_limits`**: successful, refused, unknown, stale, and local-host cases render accurately in both API and UI. No unqualified host-wide “separated” result remains. |
>
> **Required protected-asset inventory:** control home and startup/SSH configuration; authorized-key configuration and trusted authentication dependencies; control helper executable/cache; wrapper executable, configuration, request key and request state; accepted launcher and persistence configuration; their relevant parent directories; and control processes. The profile must enumerate these resources and dependency paths. Unknown dependencies refuse.
>
> **Required evidence standard:** fixtures establish recognizer behavior. Root-namespace tests establish real permission behavior where exercised. VM evidence must establish actual SSH credentials, PAM/session behavior, systemd activation, retirement, and process cleanup. Stubbed `id`, account tools, or systemd responses cannot substitute for those VM observations.
>
> **3. Exact recorded limits — all required**
>
> Display the label:
>
> > **System-item control separation checks passed**  
> > Profile: … · Checked: …  
> > Applies to the checked remote-host configuration and execution paths, subject to these limits:
>
> The accompanying limit list should state:
>
> 1. **C6 — Other privileged endpoints:** “Checks cover only the listed account grants and endpoints. Other Unix sockets, TCP endpoints, or privileged services may provide additional authority.”
> 2. **C7 — Privileged executables:** “These checks do not inventory all setuid, setgid, or file-capability executables, including those on nonlocal filesystems.”
> 3. **C8 — Indirect authority:** “Watch-only blocks direct execution as a flagged account. Shared scripts, configuration, credentials, or other inputs may still let another account acquire its authority, including root.”
> 4. **Ambient vulnerabilities:** “Kernel, authentication, service, or privileged-program vulnerabilities are outside these checks.”
> 5. **Administrator changes and timing:** “This is an installation/pre-start check, not continuous enforcement. Administrator changes after the check can invalidate it.”
> 6. **Prior compromise:** “Passing these checks does not establish that the host was never compromised or has been recovered from privileged compromise.”
> 7. **Enrolled-account authority and evidence:** “An admitted enrolled-account run retains that account’s authority. Its own output and mutable files are not independent proof of correctness.”
> 8. **Privileged update operations:** “Approved wrapper operations and the privileged code they invoke retain their documented authority. This result does not confine root or certify package scripts.”
> 9. **Scope of verification:** “The result establishes the listed identity, policy, and control-channel checks. It does not certify every privilege route, application behavior, or the desk’s own machine.”
>
> **Required:** These limits accompany the result wherever it is explained; they cannot exist only in historical reviews. Detailed expandable text is acceptable if the visible result clearly identifies the conditional scope.
>
> **4. Minimum closure of C2, C3, C4, and C5 — required unless explicitly optional**
>
> **C2 — exclude reusable privileged subjects for Pi.**
>
> The dedicated identity is exclusively for product-managed unprivileged execution. Refuse shared-UID human/service accounts, non-product authenticated sessions, and unexplained retained processes. Retirement must include remote SSH sessions, not merely local seats.
>
> For the first profile:
>
> - Refuse **every effective sudo grant to Pi**, including password-required grants. Do not analyze whether a command or timestamp configuration is safe.
> - Do not support polkit-mediated privilege for Pi. The simplest supported profile refuses hosts with installed, running, or activatable polkit machinery; absence must not be inferred from one missing unit pathname.
> - The administrator must not authenticate privileged actions for Pi or use Pi’s identity for administrative sessions.
>
> **Evidence:** a pre-existing remote session with cached authorization prevents admission or is demonstrably retired before admission. Ordinary product sessions under the restricted identity still work.
>
> **Optional:** supporting polkit or authenticated administrative sessions later. That requires a separate contract; it is unnecessary here.
>
> **C3 — replace PAM interpretation with a fixed supported profile.**
>
> Accept only exact, versioned authentication/session fixtures and their complete declared dependencies. Include the actual SSH and user-manager paths, plus any retained identity-switching paths such as `su` and sudo. Unknown modules, controls, includes, configuration dependencies, or unreadable files **refuse**.
>
> A whole accepted Debian fixture may contain its stock `pam_permit` and success-jump sequence. The recognizer need not interpret arbitrary PAM control flow.
>
> **Evidence:** positive fixtures for the exact supported stock forms; negative fixtures for altered ordering, permissive authentication, extra includes, and session-time group grants.
>
> **Optional:** additional distributions or customized PAM stacks.
>
> **C4 — remove the generic-template exception unless it is actually bounded.**
>
> The required result is retirement of control-user-manager activation through every **supported** spelling and alias. A numeric mask alone is insufficient.
>
> The smallest conservative implementation may **refuse generic `User=%i` user-manager templates entirely**. A usable restricted profile can have the generic template persistently masked and explicit, reviewed, fixed-UID instances for permitted accounts. Control instances and aliases remain refused. Unsupported overrides, generators, instance aliases, or activation configuration refuse.
>
> This restriction must be visible: an ordinary unmasked stock template would not pass that first profile.
>
> **Evidence:** a dependency on `user@<control-name>.service` while the numeric instance is masked refuses; a supported Pi manager starts successfully; attempts to activate control instances do not.
>
> **Optional:** retain the stock generic template through a separate, complete recognition rule. Supporting it is not a Part 2 acceptance requirement.
>
> **C5 — establish actual credentials, then apply them.**
>
> The launch and any reused manager must have checked numeric real/effective/saved/filesystem UIDs and GIDs, supplementary groups, and relevant capabilities. Pi must have the dedicated non-root UID and the profile’s permitted groups; unexpected retained authority refuses.
>
> For the first profile, use fixed local identity resolution and refuse unsupported `passwd`, `group`, and **`initgroups`** sources. Refuse login-time group augmentation rather than modelling it. Establish launch credentials directly or verify them through trusted kernel evidence; Pi’s `id` output is insufficient.
>
> For protected resources, the simplest rule is to refuse extended ACLs outright. If ACL support is retained, named **group** entries and the ACL mask must be evaluated using effective credentials.
>
> **Evidence:** primary dangerous group, `initgroups: sss`, SSH `pam_group`, stale supplementary groups in an existing manager, UID aliases, and named-group ACLs each cause refusal or demonstrable denial.
>
> **5. Decision 69 admission rule — required**
>
> Use three states:
>
> - **Checked authority detected:** watch-only, with the detected route.
> - **Unsupported or unknown:** watch-only, with the missing evidence.
> - **No listed trigger found:** eligible for other gates; never described as “cannot reach root.”
>
> For this contract, the finite checked mechanisms are:
>
> | Mechanism | Admission rule |
> |---|---|
> | Identity | Resolve numeric identity and all local UID aliases. UID 0 is watch-only. An enrolled identity colliding with control or Pi is an invalid enrolment and refuses the affected separation configuration. |
> | Effective sudo policy | Any positive effective sudo entry makes the account watch-only. Include group/general rules and expanded aliases. Conservatively refusing password-required or apparently limited entries avoids password, cache, and command-safety analysis. Unknown policy also blocks execution. |
> | Listed privileged groups | Check effective membership in `root`/GID 0, `disk`, `staff`, `shadow`, `docker`, rootful `podman`, `containerd`, `lxd`, `incus`, and `libvirt` where defined. Treat this as a conservative admission policy, not proof that every such membership currently yields root. |
> | Listed privileged sockets | Check effective access to the profile’s explicitly listed canonical Docker, Podman, containerd, LXD, Incus, and libvirt sockets, including ACL access. Missing sockets do not establish absence of alternate endpoints. |
> | Checked control assets | Access to protected credentials or ability to modify the protected inventory blocks direct execution. If the asset protection itself is defective, the host’s system-item result also fails. |
>
> **Required:** The profile contains the exact socket paths and protected-resource inventory. It must not silently discover additional mechanisms and then claim general privilege analysis. Polkit is refused by the first supported host profile; no enrolled-user polkit/password inventory is required.
>
> **Required watch-only coverage:** before any account login or execution, apply the identity decision to updates, discovery/exploration, trusted commands, capability probes, executable readers, health/service probes, backups, restores, repair steps, polling, cancellation, retries, queued work, and recovery.
>
> This matters in current code: checker account probes (`update-desk/crates/ud-adapters/src/checker.rs:2154`) log into enrolled accounts, and command recovery (`update-desk/crates/ud-exec/src/commands.rs:853`) selects its login separately.
>
> **Required:** Obtain admission facts through the trusted control/root path before entering the candidate identity. Even a fixed `id` command constitutes direct execution as that account.
>
> **Required:** Watch-only may retain safe data reads through existing trusted readers. Missing evidence becomes unavailable or stale; it does not justify an account login.
>
> **Required:** Recovered work is re-admitted. Previously running work is not presumed stopped or safe. Use an existing trusted observation/cancellation path where available; otherwise quarantine it without logging into the flagged account. Do not relaunch it or substitute another identity.
>
> **6. Current plan work made unnecessary**
>
> The following deletions are **required to keep the current contract bounded**:
>
> - The complete enrolled-account privilege inventory, including their PAM/password/cached-session analysis, persistence census, and setuid/capability inventory.
> - Host-wide privileged-program scanning as evidence of separation, including expansion onto nonlocal filesystems.
> - Alternate-daemon endpoint discovery as proof that no privileged service is reachable.
> - Proving that permitted accounts cannot influence every executable/configuration/credential consumed by flagged accounts.
> - Blanket stock-Debian pass expectations.
> - Unqualified “separated” wording and unconditional P229 closure. Control-channel interception leaves the threat model only under this contract’s checks and trust assumptions.
>
> The following implementation features become **optional**:
>
> - General PAM, polkit, NSS, and systemd-template interpreters.
> - Password-protected sudo support for otherwise admitted accounts.
> - The new `version-run` verb and its capture machinery. Refusing unsupported executable readers satisfies Part 2. If retained, exact executable binding, isolation, bounded concurrent capture, authenticated results, and actual descendant cleanup remain mandatory.
> - Additional supported host profiles and compatibility conveniences.
>
> **Required work remains:** control persistence retirement, cache rebuilding, effective credentials, protected assets, complete route coverage, fresh admission, independent evidence, and honest result wording.
>
> **7. Review estimate and privacy**
>
> **Optional planning estimate:** **one to two plan rounds**, then **two to three implementation/evidence rounds**—approximately **three to five further rounds**, with four a reasonable budget. This assumes the narrow refusal profile is retained and at least one usable configuration is demonstrated in the disposable VM. Part 3 and unrelated Part 1 Lows are excluded.
>
> **Required privacy disposition:** I found no confirmed private operational material in the current files examined and the targeted tracked-file scan. The address/path matches inspected were synthetic examples, test fixtures, or standard product paths. This was not a complete Git-history audit.
>
> P266’s recorded privacy finding (`update-desk/docs/reviews/astra-p266.md:16`) says a user-specific preference was removed from the current requirements but remains in earlier history. That remains a release-sanitization obligation; this review does not clear it.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. The plan is PLAN
Task 28b, in the item *Part 2: Pi's commands move*. It follows this
contract as P290 amends it, and P290 governs where the two differ. In
brief:
- **Words.** §1's three Required lines, §3's label and nine limits,
  §5's three states and its route list, and §2's evidence standard are
  quoted word for word.
- **Promises.** Each of A1 to A9 has its named test, in the shape this
  review gives. *Where each required item is planned* maps each promise,
  each closure (C2 to C5) and each P290 row to a batch and a VM stage.
- **Batches.** There are four, each reviewed alone:
  1. the desk's model of the result, its words and admission;
  2. root's checks, against fixtures captured from the two Debian 13
     baselines;
  3. the install transition;
  4. the moves of the routes.

  Three VM stages produce the real evidence: a read-only capture (VM-0),
  then E3 and E4.
- **§6's deletions.** *Removed from the earlier plan* traces each one
  line by line. The old plan text stays in reviews P260, P261 and P263,
  each marked superseded.
- **`version-run`:** not built (designer's call). Review P291-C1 found
  the first rationale incomplete. The revised plan gives a reader,
  upstream, update-kind and execution-identity table, read from the
  checker:
  - unsupported program readers are refused in system-item context;
  - fixed `dpkg-query` metadata reads and sealed Compose digests supply
    the evidence (P291-Q2);
  - user-level reads keep the item's own admitted account.
- **Open points.** The first plan's nine open points were ruled on in
  review P291, and the revised plan writes each ruling into its sections
  (*Rulings on the first plan's open questions*). Its *Open for review*
  now holds only the revision's own designer's calls. *Answer to review
  P291* maps each of P291's findings to its change.
