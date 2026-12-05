# GPT-6 Astra review P310: contract review of DESIGN section 15 (decision 77), changes required

- **Review:** GPT-6 Astra, round P310 (2026-11-16), in its own worktree, of
  DESIGN section 15 (*Deterministic updates, discovery and firefighting*,
  at `1279a0d`), with REQUIREMENTS' *Owner decision (2026-11-16)*, decision
  77 and the root `AGENTS.md`. A design review only.
- **Verdict:** **changes required.** The three-role split is sound and
  respects the owner's firefight shape; Stage 1 is a reasonable first
  delivery; most of Task 28b's separation machinery can stop. Thirteen
  findings (eleven High, two Medium) on authorization, evidence, recovery
  and the grant's lifecycle.
- **Rulings on 15.7:** point 5 (b), no general registry programs through
  the control login (fixed metadata readers stay); point 7 (a), an approval
  lapses on every new card revision; point 8 (a), pinned Gitleaks, subject
  to C12.
- **Residual risk:** a statement for the owner on what a root grant leaves
  unprotected (end of Part 1).
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to DESIGN.md at
`1279a0d`.

---

## Part 1 — Review text (P310)

> **Verdict: changes required.**
>
> The three-role split is sound and respects the owner’s chosen firefight shape. Stage 1 is a reasonable first delivery, and most Task 28b separation machinery can stop. The remaining issues concern authorization, evidence, recovery and grant lifecycle—not whether the owner may give Pi root.
>
> References below are to `update-desk/docs/DESIGN.md`. This was a document review only; no code, network or root operations were performed.
>
> 1. **P310-C1 — High — Registry programs can still affect the control channel.**  
>    **Reference:** §15.3, lines 17762–17789; §15.6, lines 18103–18104.
>
>    Root ownership, fixed argv and a cleared environment do not establish that a program is read-only. Hash-checking `ud-read` detects changes to that helper, not other writes, child processes or interference with later control-account operations. Consequently, “no influence on the desk’s channel until a labelled grant” is stronger than this design establishes.
>
>    **Suggested direction:** retain fixed metadata reads on control; refuse general program readers there or execute them through a separately bounded read identity. This does not require completing all of Task 28b Part 2. See ruling 5 below.
>
> 2. **P310-C2 — High — Source binding needs origin continuity and dispatch-time validation.**  
>    **Reference:** §15.2.1, lines 17524–17546; §15.2.3, lines 17617–17635.
>
>    An installed package’s name does not establish its source. A pip package installed from Git or a local artifact can have the same name as a different package on the configured index. Likewise, an npm registry, scoped registry or install location can change after card acceptance without changing the card. Version rechecking alone does not detect that substitution.
>
>    **Suggested direction:** bind the effective source and installation identity using available provenance, record unresolved provenance explicitly, and revalidate those bindings before execution. An ambiguous or changed origin should require approval or stop the run. Keep dependency-resolution limits distinct from the top-level source guarantee.
>
> 3. **P310-C3 — High — Retiring admission also discards constraints still needed by deterministic execution.**  
>    **Reference:** §15.2.6, lines 17740–17746; §15.6, A7, decisions 69/76 and Limit 7.
>
>    Deterministic account methods still execute package scripts; approved custom commands still execute arbitrary account code. Removing the old admission framework must not also remove account-binding checks, protected-identity exclusions or wrapperless evidence classification. Otherwise an account method could use the control identity, the desk’s identity or an unexpectedly privileged login while being presented as ordinary account work.
>
>    **Suggested direction:** retire the broad separation certificate, but retain a small execution-identity contract and honest account-evidence labels. Preserve configured-root/Pi collisions and protected-control/desk identity restrictions. Wrapperless reports cannot establish numeric identity independently. Local account updates should remain unavailable until Part 3’s necessary protection exists.
>
> 4. **P310-C4 — High — Command health checks have an authority and approval-lifetime gap.**  
>    **Reference:** §15.2.2, lines 17594–17598; §15.2.5, lines 17695–17712.
>
>    A command check runs “as the item’s identity,” which is root for several methods. This creates an owner-approved arbitrary root-command route despite point 6’s adopted exclusion. Approval validity is checked at update pre-start, but command checks also run during acceptance, daily monitoring and verification. Withdrawal could therefore leave scheduled command execution authorized ambiguously.
>
>    **Suggested direction:** specify a permitted non-root execution identity for command checks, or leave them unavailable for affected items. Check current approval before every invocation. Approval should disclose that the command may run repeatedly and automatically; exit zero does not make it read-only.
>
> 5. **P310-C5 — High — The host lock does not explicitly cover incidents and manual restores.**  
>    **Reference:** §15.2.4, lines 17642–17644; §15.2.5, lines 17705–17710; §15.4.1, lines 17805–17815.
>
>    “One update per host” and “one incident per host” are separate rules. They permit an update or manual restore to overlap an incident’s reproduction, backup, root work or final verification. Two enrolments addressing the same machine could also defeat a lock keyed only by enrolment.
>
>    **Suggested direction:** use one durable host-operation exclusion rule covering updates, restores and mutating incident phases. Define safe transfer from a quarantined failed run into recovery, without releasing the host to unrelated work. Address duplicate enrolments explicitly.
>
> 6. **P310-C6 — High — The system-packages row lacks its own target and verification contract.**  
>    **Reference:** §15.2.1, lines 17505 and 17547–17555; §15.2.4, lines 17652–17658; §15.7 point 3.
>
>    The inherited card and click contract expects an installed version and a target version. “System packages: N pending” represents a set of packages with different versions. Checking tracked applications’ health does not prove that every package in the system upgrade reached its intended state. Also, clicking the same system row again cannot resolve a held-back package while the no-holdback rule remains unchanged.
>
>    **Suggested direction:** define the row’s package/version vector, freshness, candidate-change policy, signed effect set and per-package post-checks, including dpkg state. Make “upgrade the rest” a clearly different selection or approved operation. A removal approval must name its effect; it must not silently weaken the normal system-row contract.
>
> 7. **P310-C7 — High — Capture-and-stop needs explicit incomplete-evidence and quarantine outcomes.**  
>    **Reference:** §15.2.4, lines 17659–17670; §15.4.2, lines 17819–17833.
>
>    Capture depends partly on the host that just failed. An unavailable journal, lost connection or full disk can prevent a complete record. The contract does not distinguish a partial capture from failure to save any durable record. The no-automatic-restore branch skips the batch’s remaining items but does not explicitly quarantine subsequent updates.
>
>    **Suggested direction:** durably save available evidence and explicit collection failures within bounded time. Preserve the inherited uncertainty rule: do not restore over a possibly running mutation. Define what happens when durable recording itself fails, and retain host quarantine after capture-and-stop until an explicit recovery decision.
>
> 8. **P310-C8 — High — Reproduction is a mutation inside a nominally read-only phase.**  
>    **Reference:** §15.4.3, lines 17869–17887 and 17924–17930.
>
>    Pi can request re-running the update before plan approval. The text requires owner agreement to *leave the failed state*, but does not clearly require a fresh click authorizing the reproduction itself. Starting an investigation cannot implicitly authorize another update. Furthermore, the backup taken before plan execution may already contain the reproduced broken state; restoring it does not restore the last working state.
>
>    **Suggested direction:** make reproduction an explicit owner-authorized deterministic run with its own snapshot. Retain separately named pre-update, reproduction and pre-fix backups, and specify which baseline each restore uses. For methods without automatic restore, do not promise restoration at incident close.
>
> 9. **P310-C9 — High — Grant open and close need a recoverable state machine.**  
>    **Reference:** §15.4.3, lines 17882–17908; §15.4.4, lines 17934–17949.
>
>    The listed open sequence installs sudo authority before its expiry machinery. A crash between those steps can leave an unmanaged grant. Close deletes the grant record before cleanup completes, potentially losing the information needed to retry. Verification currently precedes close, so Pi’s work can still change the host while the desk decides “fixed.” “Incident stays open” and “close when step 6 decides” also conflict.
>
>    **Suggested direction:** define durable opening, active, closing, closed and uncertain states with idempotent recovery. Establish expiry machinery before enabling authority; retain a closing record until cleanup is accounted for. Stop admissions and reconcile outstanding work before final verification. Separate an unresolved incident from an active root grant, and make renewal unable to revive an expired grant.
>
> 10. **P310-C10 — High — Expiry and close promise more than unrestricted root permits.**  
>     **Reference:** §15.1 role table; §15.4.3, lines 17893–17908; §15.4.4, lines 17938–17949.
>
>     Pi can disable the timer, alter sudoers, retain root through another identity or leave a root process outside its user manager. Therefore an unrenewed lease cannot guarantee that root authority ends within 15 minutes. Checking Pi’s UID for processes and jobs does not establish that its root descendants or other persistence are gone. Rekeying on that same host does not restore trust.
>
>     **Suggested direction:** retain the owner’s root grant, but describe expiry and close as revocation of the desk-managed access path, with best-effort host cleanup and host-reported results. Record incomplete or unconfirmed closure explicitly. Do not present these checks as proof that Pi can no longer exercise root.
>
> 11. **P310-C11 — Medium — The host label needs uncertain-open and clearing semantics.**  
>     **Reference:** §15.4.5, lines 17971–17977; §15.7 point 9.
>
>     A grant may open on the host while its reply is lost. Labelling only a confirmed `grant-open` can omit precisely the uncertain case. Reinstalling the wrapper and replacing its key also cannot justify treating later evidence as independent: root persistence may survive both.
>
>     **Suggested direction:** record “root grant attempted; outcome unknown” before dispatch, then reconcile it. Preserve historical evidence classifications. The adopted owner clearing action may acknowledge/reset the visible warning, but must remain an owner attestation rather than a technical restoration of independence.
>
> 12. **P310-C12 — High — Redaction requires semantic and runtime guarantees, not just compilable regexes.**  
>     **Reference:** §15.4.2, lines 17836–17865; §15.4.3, lines 17914–17923.
>
>     Compilation does not establish correct Gitleaks behavior for secret groups, entropy, keywords, path conditions and allowlists. Incident text also lacks ordinary repository-file context. Capping or streaming text can split a secret across scan boundaries. Finally, “denylisted files never enter the record” cannot hold for arbitrary root-command output that prints or transforms their contents.
>
>     **Suggested direction:** specify supported rule semantics and test them against a pinned reference implementation. Scan before unsafe truncation, define streaming boundaries, and block provider transmission on scanner failure. Distinguish denied file-read operations from content that arbitrary commands may emit. Clarify that the durable command log is bounded and redacted, with truncation recorded; “full output” currently conflicts with inherited caps.
>
> 13. **P310-C13 — Medium — Stage 1 needs explicit applicability gates and acceptance cases.**  
>     **Reference:** §15.5, lines 17985–18025.
>
>     Apt tracked rows, the system row and one account method are a sensible first slice. But three happy-path acceptance bullets do not establish the new contracts. Deferring approval UI, local isolation and firefighting is safe only if their dependent routes remain unavailable.
>
>     **Suggested direction:** make Stage 1 explicitly cover:
>
>     - Updates with no provider configured; unsupported methods and approval-required cards remain non-runnable.
>     - Apt and account-npm success, independent verification, and preservation of deliberately unselected items outside the authorized dependency effect set.
>     - Failed verification with successful restore, failed restore, and system-row capture-and-stop.
>     - Removal/holdback refusal, stale source or identity bindings, concurrent clicks, Stop, restart and uncertain dispatch.
>     - Real wrapper, sealed-login, user-manager and backup behavior on the VM.
>
>     If the desk runs on that VM, test the local-account boundary or keep local account updates disabled. Remote arbitrary exploration and firefighting can remain later milestones.
>
> **Rulings on §15.7**
>
> - **Point 5 — Choose (b).** Do not run general registry programs through the protected control login under the current justification. For Stage 1, refusing unsupported program readers is sufficient; retain fixed metadata readers. A separate read identity is possible later, but moving programs to Pi’s account alone does not prove read-only behavior. This preserves the relevant P293-C5 boundary without reviving the entire separation project.
>
> - **Point 7 — Choose (a).** Approval lapses on every new card revision. Health, backup, identity and source changes can alter the meaning of an unchanged command. Observation refreshes should not themselves create card revisions. Apply revocation to every approval-dependent execution route, as in C4.
>
> - **Point 8 — Choose (a), subject to C12.** A pinned Gitleaks configuration is a reasonable deterministic rule source. Acceptance requires faithful supported semantics, regression fixtures, recorded provenance/licensing and fail-closed transmission. I have not independently verified the document’s upstream release, maintenance or rule-count claims because this review excludes network access.
>
> **Task 28b disposition:** broadly correct after these changes. Retire the broad separation profile and its extensive admission machinery; keep the wrapper, control identity, account backups, independent deterministic checking and local desk-state protection. Reshape—not discard—the reader boundary, execution-identity checks, wrapperless evidence labels and grant cleanup. No additional wholesale separation work is justified merely to recover a guarantee the owner explicitly relinquished during root incidents.
>
> **Residual-risk statement for the owner**
>
> > After you approve a firefight plan, Pi has unrestricted root on this host. Staying within the plan and asking before rebooting or removing packages are instructions to Pi, not restrictions the desk can enforce. Root can alter software, backups, credentials, logs, verification tools and the grant’s expiry mechanism, and can leave access behind.
> >
> > The desk records commands submitted through its tools and attempts to revoke its managed grant at close or timeout. It cannot guarantee a complete record of everything those commands caused, detect every reboot or removal, or prove that root access ended. Later checks remain deterministic, but their host-supplied evidence is not independent of Pi. Redaction reduces recognizable-secret exposure; it cannot guarantee that no sensitive content reaches the provider.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, design only; nothing is built. DESIGN section 15 is
revised in place, and the subsections named below are its current text.
The contract is split by stage:
- 15.1 to 15.3, 15.5 and 15.6 are Stage 1's contract;
- 15.4 (firefighting) is marked *Draft: re-reviewed before it is built
  (Stage 2)*, and Stage 1 keeps **Start a firefight** unavailable.

**Rulings adopted:** point 5 (b), point 7 (a), and point 8 (a) subject to
C12, recorded in 15.7 with the coordinator's adopted options.

**Stage 1 findings**
- **C1 (High): registry programs on the control login.** 15.3's *reader
  boundary*:
  - the control login runs only the fixed metadata readers (`dpkg-query`
    metadata, the read helper's file readers, the wrapper's sealed reads);
  - system-context program readers (`registry_version`,
    `npm_global_version`, `pip_version`) and the `NpmGlobalList` and
    `PipList` listings refuse, and such cards are monitor only;
  - registry runs happen only in an enrolled account's context, as account
    evidence;
  - the hash-check argument is withdrawn.

  15.2.9's identity table and 15.6's P293-C5, A3 and 14.4-boundary rows are
  reworded to match, and the boundary row no longer claims more than the
  fixed operations establish.
- **C2 (High): origin continuity.** New 15.2.2, *Origin binding,
  revalidated at dispatch*:
  - a per-method table of installation identity and origin (apt sources and
    the plan's candidate origin; npm's prefix lock record and scoped
    registry; pip's `direct_url.json` and configured index; image registry;
    brew tap; archive repository);
  - each field is recorded *established* or *unresolved*. Only a file or a
    fixed metadata read can establish one, and an environment-supplied
    origin is unresolved;
  - an unresolved, ambiguous, local, Git or URL origin needs the owner's
    approval;
  - the snapshot freezes the binding. Pre-start and the step just before
    the method re-read it, and any change stops the item *origin changed
    since the click*;
  - dependencies are a separate, stated limit (15.1).
- **C3 (High): the identity constraints that are still needed.** New
  15.2.4, *The execution-identity contract*:
  - the bound account through its own login, never the control login;
  - refusal of uid 0, the control account, Pi's account and the desk's
    account, and of any uid collision with them. Configured root or Pi
    identities are an invalid enrolment;
  - wrapperless results keep decision 76's *Account evidence* label;
  - privilege is not analysed, and the page says so;
  - local account methods stay unavailable until Part 3.

  15.6 reshapes A7, decision 69, decision 76, Limit 7 and Batch 1 to this
  contract instead of retiring them.
- **C4 (High): command checks.** 15.2.7: a `command` check runs only as the
  item's enrolled account under 15.2.4, never as root; items with no such
  account (apt, root npm, container) cannot have one. 15.2.3:
  - the approval page states that the check runs repeatedly and
    automatically, and that exit 0 does not make it read-only;
  - approval is checked before every invocation: acceptance, verification,
    restore confirmation and the daily check;
  - a lapsed approval skips the check as *approval lapsed* and returns the
    card to *Needs your approval*.
- **C5 (High): one host lock.** New 15.2.5, *One host-operation lock*:
  - one durable lock covers updates (the system row included), automatic
    and owner-started restores, and every mutating incident phase from
    reproduction to final verification;
  - it is keyed by the machine (host key fingerprint, and `/etc/machine-id`
    where readable), and an enrolment matching another is refused as a
    duplicate;
  - reads are deferred while the lock is held;
  - a quarantined operation keeps the lock, and the owner's recovery
    decision takes it over by one compare-and-set, so the host is never
    free in between.
- **C6 (High): the system packages row.** New 15.2.6:
  - the target is a package vector (installed version, candidate version
    and origin per package) with an observation time and staleness, frozen
    by the click;
  - the plan must reproduce the vector exactly, and a changed candidate or
    a newly upgradable package ends the item *changed since the click*;
  - the signed effect set is re-simulated;
  - the post-checks are per package: dpkg version and `install ok
    installed`, `dpkg --audit` clean, nothing removed, then every tracked
    item's health;
  - *Upgrade without the held-back packages* is a distinct selection, with
    the excluded packages listed in the snapshot;
  - a removal is its own 14.6 approval naming exact packages and versions,
    never part of the row. 15.7 item 3 is refined to match.
- **C7 (High): capture and quarantine.** 15.2.8 steps 5 and 6:
  - capture is bounded in time (2 minutes in all, 20 seconds per source),
    and each part is *collected*, *failed* with its reason, or *not
    attempted*, so a partial record is never a missing one;
  - the record is saved in the desk's state before anything changes;
  - if even a partial record cannot be saved, nothing restores, and the
    item is *uncertain* with the host quarantined;
  - uncertainty comes first, so nothing restores over a possibly running
    change;
  - capture-and-stop quarantines the host until the owner's recovery
    decision (15.2.5).

  The record's table moved into 15.2.8, as Stage 1 builds it.
- **C13 (Medium): gates and acceptance.** 15.5:
  - *Stage 1 builds* lists the contracts above;
  - *Applicability gates* lists what stays unavailable, with
    `POST /updates` refusing it: methods outside Stage 1, approval-needing
    cards, `command` checks, system-context program readers, local account
    methods, firefights and remote exploration reads;
  - **A1 to A17** are the concrete VM cases: no provider, refused rows, apt
    and account-npm success with unselected items unchanged outside the
    signed effect set, the system row, a failed verification with restore,
    a failed restore, system-row capture-and-stop, removal or holdback
    refusal, stale origin, refused identities, concurrent clicks and
    duplicate enrolment, Stop and restart, uncertain dispatch, partial
    capture, the real wrapper, sealed login, user manager and `ud-xfer`,
    and the local-account boundary when the desk runs on the VM.

**Firefight findings** (15.4, Stage 2 draft)
- **C8 (High): reproduction.** 15.4.4:
  - reproduction needs the owner's own **Reproduce** click, with its own
    snapshot, under the host lock and the full 15.2.8 run;
  - keeping the failed state is an explicit choice on that click;
  - the named backups are B0 (pre-update), B1 (pre-reproduction) and B2
    (pre-fix), each recording whether the checks passed when it was taken;
  - a restore uses the latest backup taken while the checks passed, and B2
    only when the owner names it;
  - nothing is promised at close for methods without automatic restore.
- **C9 (High): the grant's state machine.** New 15.4.6:
  - the states are *requested*, *opening*, *active*, *closing*, *closed*
    and *uncertain*, durable on both sides, with idempotent verbs;
  - the expiry machinery is written before the sudoers entry is installed;
  - the closing record is kept until every cleanup step is accounted for;
  - `grant-renew` cannot revive an expired grant;
  - a lost reply is reconciled with `grant-status`, and only *cancelled
    before start* means the grant never opened;
  - *Decide* (15.4.5 step 5) first moves the grant to *closing*, stopping
    admissions and reconciling outstanding commands, and only then
    verifies;
  - the incident's states are separate from the grant's (15.4.2).
- **C10 (High): what revocation means.** New 15.4.7:
  - expiry and close revoke the desk-managed access path: the sudoers entry
    and the desk's admission of Pi's calls;
  - cleanup is best effort and host-reported, recorded as *confirmed by
    the host*, *incomplete* or *unconfirmed*, and never presented as proof
    that root ended;
  - rekeying is hygiene only;
  - the role table (15.1) no longer says Pi cannot keep its grant.
- **C11 (Medium): the label.** 15.4.9:
  - *Root grant attempted; outcome unknown* is recorded at *requested*,
    before dispatch, and only *cancelled before start* removes it;
  - from *active* or *uncertain*, the host shows the held-root label;
  - historical classifications are permanent;
  - the owner's clearing action resets only the visible warning, as an
    attestation, and later evidence carries *after owner attestation
    (incident N)*. 15.7 item 9 is refined to match.
- **C12 (High): redaction.** 15.4.8:
  - the supported semantics are stated, with path conditions treated as
    met and path allowlists exempting nothing, both erring towards
    redaction, and path-only rules listed as not applied;
  - a regression suite compares the desk's engine with the pinned Gitleaks
    release, used as a test-only reference, including each rule's own
    examples;
  - each source is scanned whole, up to a 1 MiB input bound, before it is
    cut, and a cut never splits a redaction;
  - a scanner failure, a rule-load failure or a timeout sends nothing;
  - the denylist governs the desk's own reads only, and output of Pi's
    commands is screened by the rule set alone;
  - the log is bounded at 14.5's 256 KiB per command, redacted, with
    truncation recorded, which replaces "full output" (15.4.5).

**Residual risk.** Quoted word for word in 15.4.1, as the text the desk
shows, and records as shown, when the owner approves a firefight plan.

**Task 28b disposition.** 15.6 follows it:
- the separation profile and the admission machinery retire;
- the wrapper, the control identity, account backups, independent
  checking and local desk-state protection stay;
- reshaped rather than retired: the reader boundary (P293-C5), the
  execution-identity checks (A7, decisions 69 and 76, Limit 7, Batch 1),
  the wrapperless evidence labels, and grant cleanup (A2, A4).

The counts are now 25 keep, 20 reshape and 10 retire.

**Not changed:** the network checks behind 15.4.8's Gitleaks facts were
made by the designer on 2026-11-16 (licence, rule count, fields, no
lookaround). The Rust compilation of every rule remains a build gate.
