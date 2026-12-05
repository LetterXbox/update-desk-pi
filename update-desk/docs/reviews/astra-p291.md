# GPT-6 Astra review P291: Task 28b Part 2's plan, changes required

- **Review:** GPT-6 Astra, round P291 (2026-11-16), in its own worktree,
  of `git show 9908db9`. That commit is the Part 2 plan rewritten to the
  P288 contract as amended by P290, written by Opus 5.5 through a helper
  session. Docs and code read only; nothing was built or run.
- **Verdict:** **changes required.** The contract wording, scoped result,
  limits and deletion traces are faithful, and the four-batch cut is
  workable. Nine findings, seven of them High:
  - C1, the reader reachability claim;
  - C2, the launch routes against the credential census;
  - C3, the protected-asset rule, which rejects its own installation
    (Medium);
  - C4, a circular transition-completion condition;
  - C5, Pi's writable `authorized_keys`;
  - C6, polkit transition evidence;
  - C7, socket access and secret reads for Pi;
  - C8, admission freshness on every entry point;
  - C9, intermediate gates and unsealed-host policy (Medium).

  Rulings on the author's nine open questions: Q1 keeps watch-only
  without the coordinator's opt-in. Q5, Q6 and Q8 accept the
  coordinator's suggestions. The estimate is six to eight more rounds.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the author's
worktree are written as repository paths. Line numbers refer to
`9908db9`.

---

## Part 1 — Review text (P291)

> **P291 verdict: CHANGES REQUIRED.**
>
> Reviewed commit `9908db9` against `15be64c`, P288 and P290, and the relevant unchanged Rust source. No files were edited; no builds, tests, commits, pushes or host operations were performed. References below point to the author’s worktree at the reviewed commit.
>
> The quoted contract wording, scoped result, recorded limits and deletion traces are substantially faithful. All required IDs appear in the mapping. However, several implementation choices contradict those obligations, and some proposed tests could pass without establishing the required property.
>
> 1. **P291-C1 — High: the reader-disposition argument relies on an incorrect reachability claim.**
>
>    PLAN:10241 (`update-desk/docs/PLAN.md:10241`) says npm requires `file_version` and no assistant card can use `registry_version`. The code does not establish that universally: the npm/PyPI reader restrictions apply inside specific upstream/update pairings, while the GitHub and HTTP upstream arms accept other non-apt/non-container combinations. See checker.rs:2044 (`update-desk/crates/ud-core/src/checker.rs:2044`) and checker.rs:2119 (`update-desk/crates/ud-core/src/checker.rs:2119`).
>
>    **Failure route:** an npm or pip card with a linked GitHub upstream can reach a program reader despite the plan’s claimed exclusion. Moving that reader into Pi’s identity makes its check/pre-start value forgeable. A root-owned npm prefix also disproves the claimed absence of system-item consumers, although its existing backup gate currently prevents completion.
>
>    The blanket move also changes account-relative npm/Python reads: Pi’s default prefix or Python environment is not necessarily the enrolled account’s installation.
>
>    **Required change:** enumerate reader × upstream × update-kind × execution-identity combinations, including owner cards and inventory-only records. Preserve admitted enrolled-account context or refuse the unsupported combination. Add named check/click/pre-start tests for the GitHub/HTTP cases and wrong-account environments. Refusing `version-run` remains permissible; this rationale for refusing it is incomplete.
>
> 2. **P291-C2 — High: the credential census and the proposed execution routes do not fit together.**
>
>    PLAN:10161 (`update-desk/docs/PLAN.md:10161`) requires every Pi process to have no supplementary groups and reside inside Pi’s manager cgroup. Yet discovery, exploration and readers currently execute directly through SSH, and Batch 4 explicitly assigns `LAUNCH_UNIT` only to the update-command route. See explore.rs:715 (`update-desk/crates/ud-adapters/src/explore.rs:715`) and PLAN:10589 (`update-desk/docs/PLAN.md:10589`).
>
>    **Failure route:** a legitimate product SSH shell or reader runs outside the manager cgroup and causes refusal, or the implementation exempts it without establishing its credentials. Separately, an ordinary `initgroups` result can contain the primary GID in the supplementary vector; “no supplementary group” can reject a harmless stock credential set.
>
>    **Required change:** specify the checked launch mechanism for every route, including SSH launchers and polling. Define permitted numeric credential sets, allowing a redundant primary GID where the supported baseline produces it. E4 must observe real/effective/saved/filesystem IDs, supplementary groups and capabilities of the actual launch processes and descendants—not merely show that they are “Pi’s.”
>
> 3. **P291-C3 — Medium: the blanket protected-asset rule rejects the installation it requires.**
>
>    PLAN:9904 (`update-desk/docs/PLAN.md:9904`) includes persistent masks and effective systemd search directories, then applies “no link except a recognised filesystem alias” and P269’s layout rule to every entry.
>
>    **Failure route:** the required persistent mask is a symlink to `/dev/null`, not a usrmerge/shell alias. Recognized systemd runtime and generated-unit paths also reside under `/run`, whereas the stated P269 profile permits tmpfs only for `/tmp`. Applying these rules literally rejects both baseline families after installation. Cron/at spool ownership and permissions need similarly specific treatment.
>
>    **Required change:** define resource-specific protection rules. Preserve P269 for the installation/home paths it governs; explicitly recognize checked persistent-mask links and the required stock runtime infrastructure. Add positive tests for the actual installed inventory on both families, alongside redirected-link and writable-dependency negatives.
>
> 4. **P291-C4 — High: the transition’s completion condition is circular.**
>
>    PLAN:10482 (`update-desk/docs/PLAN.md:10482`) runs the staged wrapper’s check before transition, makes an in-progress transition refuse, then requires the full check to pass before changing that record to complete at PLAN:10517 (`update-desk/docs/PLAN.md:10517`).
>
>    **Failure route:** the initial check rejects the old state installation is supposed to retire; the final check rejects its own in-progress record. Clearing the marker early to escape this cycle would open an admission window.
>
>    **Required change:** distinguish read-only prerequisite checks, installer-only validation of the prospective completed state, and externally usable admission. Keep execution disabled until an atomic, durable completion step. Test first installation, re-establishment, interruption at each boundary and retry—not just scripted step ordering.
>
> 5. **P291-C5 — High: Pi-writable SSH authorization contradicts the product-only identity requirement.**
>
>    PLAN:10108 (`update-desk/docs/PLAN.md:10108`) explicitly permits Pi to edit its own `authorized_keys` between checks.
>
>    **Failure route:** Pi installs another key, creates a non-product SSH session, then restores the checked file. The identity has acquired a new authentication path without any administrator change. The transition marker stops compliant desk dispatch; it does not prevent that SSH login from racing retirement.
>
>    **Required change:** use a root-controlled effective authorization path whose parents Pi cannot replace, recognized by the fixed SSH profile. Prevent new Pi authentication during retirement. Test attempted key replacement, a non-product login, and reconnection during transition. Merely checking the file’s current bytes is insufficient.
>
> 6. **P291-C6 — High: the polkit transition and evidence can miss the condition they claim to establish.**
>
>    PLAN:10510 (`update-desk/docs/PLAN.md:10510`) restarts the authority only if it already runs. That leaves an installed but inactive, D-Bus-activatable authority without the required demonstrated fresh process and policy load.
>
>    The cached-authorization test at PLAN:10538 (`update-desk/docs/PLAN.md:10538`) removes a temporary grant before installation, but does not require proof that retained authorization still exists immediately before transition. A direct grant need not create a cache, and setup changes can invalidate authorization.
>
>    **Failure route:** the test observes denial after installation even though there was never a live cached authorization to retire. Likewise, Q4’s isolated denial could result from ordinary action defaults or unavailable authentication rather than the product rule.
>
>    **Required change:** establish a real retained authorization through the supported authentication flow, demonstrate its reuse immediately before transition, and preserve the subject until retirement starts. Exercise a genuinely outstanding authentication transaction. For installed polkit, establish and identify the authoritative D-Bus owner/process and successful checked-policy activation, including the initially inactive and reboot cases. Include positive controls showing that the test action would otherwise authorize/challenge and that another account still works.
>
> 7. **P291-C7 — High: effective-access checks are incompletely applied to Pi and protected credentials.**
>
>    The removal trace replaces Pi’s groups/socket checks with C5 at PLAN:10750 (`update-desk/docs/PLAN.md:10750`). C5 restricts groups, but the socket-access calculation is described as decision-69 admission for enrolled identities.
>
>    **Failure route:** Pi has only its permitted group but receives access to a listed canonical privileged socket through a named-user ACL or world-accessible mode. Group restriction does not close that already-listed mechanism.
>
>    Also, PLAN:10016 (`update-desk/docs/PLAN.md:10016`) treats protected-asset admission as following from A5’s ownership rules. Non-writability does not establish confidentiality. The proposed A5 tests omit explicit reads of protected credentials.
>
>    **Required change:** apply the finite listed socket-access rules to Pi’s actual credentials as a host-separation refusal. Preserve explicit secret-read protections and test them with real credentials. This requires no additional endpoint discovery or general privilege inventory.
>
> 8. **P291-C8 — High: fresh admission is specified concretely only for system-item starts.**
>
>    PLAN:10614 (`update-desk/docs/PLAN.md:10614`) obtains a fresh result for a system item, then says enrolled-account items use “that result.” The other route descriptions check an admission state without specifying when its trusted facts must be refreshed.
>
>    **Failure route:** an enrolled-only queued run, standalone exploration or executable read uses an earlier eligible state after the account gains a sudo grant. No system-item start occurs to obtain the fresh result.
>
>    **Required change:** specify the admission acquisition and freshness boundary for each execution entry point, including workflows without a click. Add tests that change enrolled-account authority before standalone discovery/read operations, an enrolled-only queued run and recovery, asserting zero candidate-account logins.
>
> 9. **P291-C9 — Medium: the intermediate gates and unsealed-host policy are ambiguous.**
>
>    PLAN:10305 (`update-desk/docs/PLAN.md:10305`) suppresses accepted passed results until Batch 4. That prevents an early success label; it does not itself prevent existing executable-reader/exploration routes from entering control after Batch 3’s cleanup.
>
>    There is also a direct policy contradiction: PLAN:9867 (`update-desk/docs/PLAN.md:9867`) leaves unsealed system items unchanged, whereas PLAN:10603 (`update-desk/docs/PLAN.md:10603`) makes every system item without a passed result monitor-only.
>
>    **Required change:** choose one explicit final policy for unsealed hosts. Specify how intermediate builds block execution, or keep them non-deployable and require transition re-establishment with the final route implementation before accepting its result. Test behavior, not only result validation.
>
> **Rulings on the nine open questions**
>
> | Question | Ruling |
> |---|---|
> | **Q1 — Hosts without trusted admission** | **Keep watch-only under this contract.** Accept the coordinator’s default; reject the proposed opt-in exception as a P291 implementation choice. It would change P288’s explicit “unsupported or unknown → watch-only” rule. A frozen setting and warning do not satisfy that rule. Such an exception needs an explicit contract amendment; I am not making one here. |
> | **Q2 — Readers** | **Accept fixed `dpkg-query` metadata reads** with fixed argv, validated package data, absolute trusted executable/dependencies and controlled environment. Accept sealed Compose evidence with correct service/repository binding and unavailable results for ambiguity. **Reject the blanket program-reader move as written**, for C1. Preserve the distinction between admitted account evidence and independent system-item evidence. |
> | **Q3 — Programs in root’s check** | **Accept.** Supported sudo/systemd/polkit queries may be trusted-base operations. Fix argv and dependencies, prohibit candidate-account execution, bound time/output, and refuse unknown/error/incomplete responses. Describe them honestly as queries; they may produce ordinary audit/logging effects. |
> | **Q4 — Proof of loaded policy** | **Insufficient as stated.** Accept a bounded proof using the supported implementation, complete checked loading paths, identified fresh authoritative process, readiness/load evidence and discriminating functional VM tests. C6 supplies the missing observations; no general polkit interpreter is required. |
> | **Q5 — UID aliases** | **Accept the coordinator’s conservative refusal.** Refuse additional local names sharing control or Pi’s UID. Pi aliases are already forbidden. Still mask the control account’s canonical name and numeric spelling, establish supported parser behavior, and test that adding an alias invalidates admission before execution. Update the plan’s alias-positive expectations consistently. |
> | **Q6 — Empty passwords with `nullok`** | **Accept the proposed bounded refusal.** Where the supported `su` authentication path retains `nullok`, refuse any empty local shadow password field; unreadable/incomplete evidence also refuses. Locked fields are not empty fields. Add a real `su` negative test. This closes a named supported authentication route without restoring the withdrawn general enrolled-account password analysis. |
> | **Q7 — Pi’s writable `authorized_keys`** | **Reject.** Exact-content checks alone do not disable non-product authentication. Apply C5; Pi’s entire home need not become root-owned. |
> | **Q8 — sudo prerequisite** | **Accept the coordinator’s suggestion.** Document a supported prerequisite installation procedure and refuse precisely, before changes, when it is missing. The product need not install packages. |
> | **Q9 — Non-passed wording** | **Accept the general wording**, after resolving C9. Unknown/stale/refused displays must state the actual execution consequence and distinguish system-item eligibility from enrolled-account admission. A local host receives no Part 2 success result. |
>
> The **six executable reader-template categories and seven registry entries are correct counts**. The claimed consumer restrictions and “no cost” conclusion are not established. `version-run` can remain unbuilt: unsupported combinations can be refused, and independent supported metadata can supply evidence. Moving a program to Pi is an execution-isolation decision, not an evidence-trust upgrade.
>
> The **four-batch cut is workable**. Batch 1 can be reviewed as a disabled data model; Batch 2 against VM-0 fixtures; Batch 3 with E3; Batch 4 with E4. Each review remains provisional for the integrated claim. The final gate needs both complete route enforcement and valid transition evidence. Suppressing “passed” alone is insufficient.
>
> For **C4 VM evidence**, keep the real named-instance/P264 case, effective mask resolution after reload, activation attempts, pending/generated/transient cases and post-reboot observations. Under Q5’s refusal policy, an added UID alias must demonstrably block admission; there need not be an accepted alias-bearing host. Both baseline families remain mandatory. Fixture acceptance and stubbed commands cannot replace those observations.
>
> I estimate **six to eight further rounds**: one–two plan/profile closure rounds, four batch reviews with E3/E4 attached, and one–two correction/evidence rechecks. This excludes Part 3 and unrelated work.
>
> I found **no new private operational material in the examined additions**. Existing owner-specific deployment/testing material remains in REQUIREMENTS:142 (`update-desk/docs/REQUIREMENTS.md:142`) and REQUIREMENTS:237 (`update-desk/docs/REQUIREMENTS.md:237`). P266/P290’s release-sanitization and history obligations remain open; this was not a full history audit.

---

## Part 2 — Responses

- **Q1:** the coordinator accepts the ruling. A host without a trusted
  admission result keeps its enrolled accounts watch-only, and the
  opt-in setting is not adopted.
- **C1 to C9 and Q2 to Q9:** answered in `b32e24e`, PLAN Task 28b
  *Answer to review P291*. P293 judged C1 to C9 substantially answered,
  apart from the five points it raises.
