# GPT-6 Astra review P297: the contract amendment for hosts without a root wrapper

- **Review:** GPT-6 Astra, round P297 (2026-11-16), in its own worktree,
  at `edaceb5`. This is a design round. The accepted Part 2 plan made
  every enrolled account on a host without a trusted admission result
  watch-only (P291-Q1). That contradicts REQUIREMENTS: Homebrew on a Mac
  is supported, and decision 49 keeps user-level work on wrapperless
  hosts. The coordinator decided that the contract must be amended, and
  asked Astra to word the amendment. Docs and code read only.
- **Verdict:** **the recommendation is accepted, with qualifications.**
  The amendment text for P288 §5 and decision 69 is given word for word:
  - **The setting:** a per-host owner setting, off by default, *"Allow
    user-level work without an admission check"*;
  - **Its scope:** only for a host configured without a working trusted
    root wrapper. A wrapper that fails never downgrades a host into the
    exception;
  - **Its labels:** results carry a permanent label, and limits 7 and 9
    are changed.

  Astra also lists plan additions per batch, some of them before or in
  Batch 1, and five more conflicts with REQUIREMENTS, each with its
  smallest fix:
  - account-scoped discovery;
  - Homebrew on Linux;
  - the Mac launcher (`setsid`);
  - unpinned updates through Pi;
  - account-bound GitHub-tracked and manual records.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`edaceb5`.

---

## Part 1 — Review text (P297)

> **P297 ruling: accept the recommendation, with the qualifications below.** P291-Q1 was consistent with P288’s wording but incompatible with the owner’s required wrapperless user-level workflow. Amend the contract explicitly; do not describe the exception as a successful admission check.
>
> Reviewed HEAD `edaceb5a8695b37a7a7f783c987c023959dac384`. Read-only: no edits, builds, tests, commits, pushes, or real-host operations.
>
> **1. Amendment text**
>
> The following can be quoted verbatim as an amendment to P288 §5:
>
> > **Wrapperless user-level execution — owner-selected exception**
> >
> > The three admission evidence states remain: “Checked authority detected”, “Unsupported or unknown”, and “No listed trigger found”. Owner permission to proceed without admission is a separate execution-policy state; it must never be represented as “No listed trigger found” or as a passed check.
> >
> > Settings provides the per-host option **“Allow user-level work without an admission check”**. It is off by default. Only the authenticated owner can enable it. The desk and Pi never infer permission from an account’s apparent privileges, a failed check, or the owner’s request to discover or update an item.
> >
> > This option applies only to a host explicitly configured for operation without a working trusted root wrapper, including macOS and hosts without systemd. A missing system-item pass is not sufficient. A timeout, stale result, unsupported admission policy, incomplete transition, or failure of an expected wrapper does not activate this exception. Loss of a previously working wrapper does not automatically convert existing work to wrapperless operation.
> >
> > While the option is off, enrolled accounts without trusted admission remain watch-only. While it applies and is on, the host’s enrolled non-root accounts may perform their own user-level work under their own identities, subject to all other applicable gates. This includes account-scoped discovery, exploration, checks, readers, updates, backups, restores, verification, polling, cancellation and recovery. It grants no permission to execute system items, use the control identity for account-selected code, or bypass invalid-enrolment and identity-collision rules.
> >
> > The exception does not establish that an account lacks administrative authority. Pi receives the account’s ordinary authority, which may include a route to root. The product makes no admission, privilege-containment or independent-account-evidence claim for this execution mode. This is an expressly recorded limit, not an additional privilege granted by the desk.
> >
> > An update click freezes the exception setting, host and enrolled-account bindings, configuration revision and execution mode. Enabling the option later cannot authorize an earlier click. Work without a click uses the owner’s current setting and its existing operation authorization; the setting itself starts no work. Every entry point checks the applicable policy and bindings before entering the account.
> >
> > Every observation and run result obtained through the exception permanently records and visibly displays that admission was not checked and that account-supplied evidence is not independently established. Later checks or configuration changes do not upgrade historical evidence.
> >
> > Once the desk establishes that a working trusted wrapper is available, the exception ceases to authorize further account entry. Normal fresh admission is then required, independently of whether system-item separation passes. Incompatible bindings or unavailable admission stop further dispatch; they never cause fallback to another identity or to the exception. Previously started work is reconciled through an authorized path, or quarantined when none exists.
> >
> > The exception does not authorize an update without the owner’s Update click, waive backup and restore requirements, or remove separate approval requirements for rebooting or removing packages. It does not authorize privileged operations outside the existing wrapper contract.
> >
> > Part 2 implements this exception for remote hosts. Local execution remains subject to Part 3 and decisions 51 and 61; the setting does not waive protection of the desk’s identity, state or credentials.
>
> For decision 69, replace its substantive rule with:
>
> > **Checked enrolled-account admission, with an explicit wrapperless exception.** Where trusted admission is available, an enrolled identity is watch-only if any checked mechanism detects authority, or if its required policy evidence is unknown or unresolved. Any positive effective sudo permission counts, including password-required, command-limited and non-root RunAs permissions, as does membership of a listed privileged group. Password availability, timestamps and command safety are not analysed. The decision covers numeric identity, aliases, every execution route, and queued and recovered work.
> >
> > Where no working trusted root wrapper is available, accounts are watch-only by default. The owner may enable **“Allow user-level work without an admission check”** for that host, under P288 §5’s wrapperless exception. Eligible user-level work then runs as its own enrolled account, with permanently labelled unchecked admission and account-supplied evidence. This is permission to proceed without the check, not an admission pass. It enables no system-item execution and cannot override a failed or unavailable check on a host expected to supply trusted admission. When a working trusted wrapper becomes available, normal admission governs further account entry.
>
> The critical qualification is **no automatic downgrade on wrapper failure**. Otherwise an account could obtain the exception by disrupting the very check intended to restrict it.
>
> **2. Labels and the nine limits**
>
> Use a visible result label:
>
> > **Admission not checked — owner enabled wrapperless user-level work. This account may be able to reach root. Account-supplied results are not independent proof of correctness.**
>
> Show it on account eligibility, relevant observations, update review, run details and terminal outcomes, including failure, Stop, uncertainty and recovery. Persist it in the API and durable result data. Do not bury the admission status solely in expandable text.
>
> The host must separately say:
>
> > **System-item control separation not established. System items are monitor-only.**
>
> Do not attach a fabricated profile or “checked” timestamp to unchecked admission. Record the policy revision and observation/execution time instead.
>
> Keep nine recorded limits. Replace limit 7 with:
>
> > **Enrolled-account authority and evidence:** “An admitted enrolled-account run retains that account’s authority. A run permitted by the owner’s wrapperless setting has not passed admission and may have administrative authority. In either case, the account’s own output and mutable files are not independent proof of correctness.”
>
> Append to limit 9:
>
> > “It does not cover user-level execution permitted without an admission check.”
>
> Limits 1–6 and 8 remain unchanged, as does P290’s enrolled-account polkit qualification. The wrapperless label must carry its own relevant explanation; displaying the nine limits must not suggest that wrapperless hosts passed the system checks.
>
> **3. Interactions**
>
> - **System items and the scoped claim.** Decision 70, A1–A6’s system/control guarantees, the dedicated Pi identity, and the control-operation allowlist remain unchanged. A wrapperless setting cannot produce *System-item control separation checks passed*. A working wrapper may independently admit an enrolled account even when the system-item result fails, as P293 already permits.
>
> - **Local host.** Part 2 still gives it no success result. The new setting cannot route work through the desk’s own user or bypass Part 3. Local user-level support must use the dedicated desk account required by decision 61. Do not silently extend the remote exception to the current local transport.
>
> - **Decision 49.** Admission and root confirmation are separate axes. Wrapperless runs carry **both** the new admission label and the existing *on the account’s own evidence, not confirmed as root* label. Decision 50’s network-storage setting does not waive admission. Conversely, admission does not prove a backup was confirmed as root.
>
>   Preserve decision 49’s frozen evidence classification for an existing run. A wrapper acquired midway does not retroactively confirm earlier evidence. The new rule governs whether the next account entry may occur; the existing backup/restore classification governs what that run may claim.
>
> - **P293-C5 and readers.** Supported user-level program readers run as the item’s **admitted or explicitly permitted wrapperless account**, preserving its prefix, Python environment and home. They never move to the dedicated Pi identity or inherit system-item evidence status. Apply this to never-sealed hosts too; the current “Part 2 host, and any sealed host” wording is insufficient.
>
>   **Owner-trusted `custom` version readers can also run in an explicitly bound enrolled-account context**, subject to their existing trust requirements. However, this is not entirely “as today”: the current card checker rejects `custom`, while catalog custom readers bind trust to the host’s execution context. See checker.rs:1403 (`update-desk/crates/ud-core/src/checker.rs:1403`) and runner.rs:216 (`update-desk/crates/ud-adapters/src/runner.rs:216`).
>
>   Therefore, add explicit account binding for eligible owner-authored catalog readers. Existing trust for the control login must not be transferred automatically. Preserve the prohibition on assistant-granted custom trust and assistant-requested custom rechecks.
>
>   The **separation-based** program-reader refusals apply in system/control context. Other reader restrictions—identity binding, provenance, secret filtering and valid custom trust—still apply everywhere.
>
> - **P291-C8 freshness.** Checked execution still acquires fresh trusted admission at every specified boundary. Wrapperless execution has no trusted privilege facts to refresh. Instead, every boundary checks:
>   1. The applicable frozen permission for clicked work, or current permission for non-click work.
>   2. The host, account, credential and configuration bindings.
>   3. Whether the wrapperless mode still applies; known wrapper availability switches the gate to normal admission.
>   4. Existing expiry, cancellation, authorization, quarantine and operation-specific gates.
>
>   Do not demand a sealed admission result on this branch. Equally, an account’s `id` output is not a substitute for trusted admission. Existing identity probes may run after the exception gate, with their evidence limitations preserved.
>
>   Explicit withdrawal must block new account entries. If reconciliation would require entry now forbidden, use an independently authorized observation/cancellation path or quarantine. Never assume the old process stopped.
>
> **4. Additions to PLAN Task 28b**
>
> | Batch | Required addition |
> |---|---|
> | **Before Batch 1** | Record P297 as amending P288 §5, P291-Q1 and P293’s blanket no-pass exploration ruling. Reconcile decision 69, final-host policy, reader rules, freshness wording and historical disposition summaries. Scope A1/A7/A8 to distinguish checked admission from the explicit exception. |
> | **Batch 1 — model, settings and words** | Add the owner-only, default-off host setting; distinguish wrapperless configuration from expected-wrapper failure; keep admission evidence separate from execution permission. Add snapshot bindings, durable evidence labels and explicit withdrawal semantics. Update API/UI states and limits 7 and 9. |
> | **Batch 1 — reader/discovery bindings** | Represent account-scoped discovery and owner inventory readers explicitly. Bind custom-reader trust to that execution context. Do not infer ownership or transfer existing control-context trust. |
> | **Batch 2 — root checks** | Preserve the checked profile. Add negatives proving that failed, partial, stale or unsupported wrapper replies cannot activate the exception. No Mac admission profile or replacement privilege inventory is required. |
> | **Batch 3 — transition** | Specify that successful wrapper establishment disables further exception use. Test the interaction with queued work and in-flight reconciliation. Preserve S1/S2/S3, locking and P295’s durability corrections. |
> | **Batch 4 — routing** | Route every permitted user-level entry point through its enrolled account, including discovery, readers, checker probes, updates and recovery. Keep system/control refusals unchanged. Rename and narrow tests currently asserting that hosts without a pass run nothing Pi chose. |
> | **Batch 4 — lifecycle tests** | Cover default-off, opted-in execution, late enablement after click, withdrawal, wrapper arrival, wrapper failure without downgrade, account changes, restart, polling, quarantine and permanent labels. Exercise all named entry points, not just update start. |
> | **Batch 4 / E4 — compatibility** | Preserve non-systemd execution and add Mac-compatible launch/poll/stop/recovery support or a concrete supported prerequisite. Add fixtures for Mac and Linux Homebrew, plugin/self-update work, GitHub-linked cards and manual account-bound records. Actual platform observations must precede a claim of tested Mac update support. |
>
> **No accepted batch boundary needs to move.** Batch 1 remains disabled and non-deployable; Batch 4 activates the integrated routes. VM-0, E3 and the two-family E4 evidence remain required. Platform-specific evidence is additional acceptance coverage, not permission to test a real Mac or deploy during this review.
>
> **5. Further requirement conflicts and smallest fixes**
>
> 1. **Owner-directed discovery without a system-item pass.**  
>    The accepted policy blocks exploration wholesale, including a host whose enrolled account could otherwise be admitted. That exceeds what protecting the system control channel requires. See PLAN:9873 (`update-desk/docs/PLAN.md:9873`).
>
>    **Smallest fix:** allow account-scoped discovery/exploration under fresh enrolled admission or the wrapperless setting. Keep bounded automatic reads, owner review of other proposed commands, and control-context restrictions. The setting must not turn discovery into update authorization.
>
> 2. **Homebrew on Linux is incorrectly excluded from the listing discussion.**  
>    PLAN says `BrewList` is macOS-only, while the implementation explicitly includes Linux’s standard prefix. See PLAN:10614 (`update-desk/docs/PLAN.md:10614`) and discovery.rs:19 (`update-desk/crates/ud-adapters/src/discovery.rs:19`).
>
>    **Smallest fix:** cover Homebrew metadata discovery and readers on both platforms, with the correct account and helper. Preserve the rule that reads do not invoke `brew`.
>
> 3. **The Mac update path has an independent launcher blocker.**  
>    The non-systemd launcher refuses without `setsid(1)`; its source explicitly notes that macOS ships none. The admission amendment alone therefore does not make ordinary Mac updates work. See commands.rs:147 (`update-desk/crates/ud-exec/src/commands.rs:147`).
>
>    **Smallest fix:** supply a supported session-launch mechanism or a documented, checked prerequisite, and verify launch, process-group observation, Stop and recovery on macOS. Do not claim compatibility from Linux fake-transport tests.
>
> 4. **Unpinned updates must remain available through Pi.**  
>    A blanket refusal of “custom steps” can be misread as prohibiting `brew upgrade` or a plugin manager’s updater. That would contradict the required generic update workflow.
>
>    **Smallest fix:** explicitly distinguish retired owner-argv execution through the control login from Pi-selected commands during an authorized user-level update. Preserve the latter.
>
>    Do **not** revive the October separate acknowledgement, exact-candidate freeze or exact-version postcondition: November’s owner decisions supersede them with one Update click, Pi-selected commands and installed version **equal to or newer than** the target. DESIGN:16751 (`update-desk/docs/DESIGN.md:16751`) records that resolution.
>
> 5. **GitHub-tracked apps need account-scoped evidence paths.**  
>    GitHub is an upstream source, not an execution identity. The checker permits GitHub/HTTP-linked npm and pip cards with program readers; blanket control-context refusal must not become a ban on those user-level records. See checker.rs:2036 (`update-desk/crates/ud-core/src/checker.rs:2036`).
>
>    **Smallest fix:** preserve supported readers under the item’s account, plus fixed metadata and owner-supplied upstream links. Account-derived discoveries may be labelled account evidence; arbitrary Pi command output must not become independent upstream-binding evidence. Unsupported system-context readers remain unavailable until replaced by a supported source.
>
> 6. **Manual records must retain a useful account-scoped path.**  
>    Safe manually entered records remain possible; the accepted plan does not abolish manual entry outright. Its restriction that every inventory-only reader uses control does, however, eliminate legitimate owner-trusted user-level program/custom monitoring. See PLAN:10608 (`update-desk/docs/PLAN.md:10608`).
>
>    **Smallest fix:** let the owner explicitly bind an inventory record to an enrolled account and establish custom trust for that context. Keep saving a record distinct from accepting its evidence or making it update-eligible.
>
> Do not restore npm discovery by indiscriminately moving `npm ls` to an enrolled account: the requirement against running package managers merely to read them still applies. Prefer metadata listing where required; Python’s existing `importlib.metadata` reader is a different mechanism.
>
> I found no basis to remove the owner-accepted perform/restore gates or to promise every possible GitHub application is executable. Those are distinct from the blanket admission regression.
>
> **6. Private operational material**
>
> Existing owner-specific deployment and testing arrangements remain in REQUIREMENTS:138 (`update-desk/docs/REQUIREMENTS.md:138`) and REQUIREMENTS:237 (`update-desk/docs/REQUIREMENTS.md:237`), with corresponding DESIGN/PLAN material. The tracked AGENTS.md:3 (`AGENTS.md:3`) also contains workstation-specific policy paths.
>
> These remain release-sanitization obligations. I found no credentials or concrete private LAN addresses in the reviewed material. Synthetic example paths in older reviews are not private deployment evidence. This was not a complete repository-history or secret audit.

---

## Part 2 — Responses

- **The coordinator adopts the amendment as decision 76** (DESIGN 13),
  and also adopts the five conflict fixes. Both are adopted under the
  owner's standing instruction of 2026-11-16.
- **The plan changes** are folded into Task 28b Part 2 with Batch 1
  (_to be recorded with the batch_).
