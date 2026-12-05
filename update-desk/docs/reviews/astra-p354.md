# GPT-6.2 Astra review P354: P353 fix attempt 1, follow-up 2 and the whole Stage 1 VM acceptance run (VM acceptance open)

- **Review:** GPT-6.2 Astra, round P354 (2026-11-25), in its own checkout of
  HEAD `bc29975`. It covers `19efb9d..bc29975`: P353 fix attempt 1, P353
  follow-up 2, and the trials record of the whole run on `f7f7baa`'s build.
  The code was written by Opus 5.5 through a helper session. Code read
  only; the checks and VM results are as the implementer reported them.
- **Verdict:** Stage 1 VM acceptance stays open, the ticked checkbox is
  corrected, and the first real-server update stays held. Batch 6 keeps its
  intermediate acceptance. The two-VM run keeps its functional credit.
- **P353 findings:**
  1. **Pre-start — partial.** The machine decision compares the reply with
     a digest read before the SSH await; a binding made non-current during
     that await still admits `id -un`.
  2. **A40 tracked-account reads — partial.** Loss of the tracked binding
     while `ss` is pending still admits the per-PID cgroup reads.
  3. **Account-operation admission — partial, high priority.** The npm
     registry fallback and the candidate fetch send again under one
     admission, and Restore's and discard's transfer callbacks check only
     run state, so a rename can follow a lost binding.
  4. **Backup provenance — closed.**
  5. **Configured Pi identity — closed.**
- **New points:**
  - **Restart deadline** (before VM acceptance): the restart's control read
    starts with the full call timeout before the recovery bound is loaded,
    so an expired row can still start it and a silent login can delay the
    *uncertain* disposition past `recover_by`.
  - **Literal `root` per-user login** (before real-host enrolment, its
    zero-login control in the corrected A11 run): the probe runs commands
    through it before validation refuses it.
  - **Routine Pi probe** (before first rollout): accepted; DESIGN 15.2.9's
    "nothing outside a grant" and the trials description are to name the
    narrow capability-probe exception.
  - **Legacy Pi-per-user record** (before upgrading an affected
    installation and before first release): "enrol again" is not an
    established remedy; a supported, tested recovery is needed.
- **Accepted:** the follower held to the run's identity, the restart's
  identity decision, the Pi name derivation and early refusal, A2's first
  applicable refusal, the corrected gate sentence ("yet" and "so far" are
  redundant), and the reused `ud-read-helper` for functional credit.
- **Trials record qualifications:** A2's system-context leg names its POST
  response, A12's inherited effects and A20's `!` variant are stated as
  such, A40's ordering evidence is stated as end order, and the binary set
  is one staged set with a reused helper.

## Part 1 — Review text (P354)

> **P354 verdict — keep Stage 1 VM acceptance open at `bc29975`.** The two-VM run earns functional credit, including the re-signed apt legs and both A40 outcomes. It also exposes a distinction that matters for sign-off. The desk now checks identity when it enters an account operation, but several operations issue a second SSH request after the binding can have been withdrawn. Restore can reach a mutating rename this way. P353 Part 2 requires all five findings closed before the final run. The coordinator can report the trial results to the owner, but should correct the ticked checkbox and hold the real-server go-ahead. (`docs/reviews/astra-p353.md:95`, `docs/PLAN.md:19378`)
>
> I inspected the 18-commit range read-only. The changes after `f7f7baa` are documentation only. I did not compile Rust or rerun the VM harness. The 2,898 passes, lint and release checks, disabled-fix results, staged binary hashes, and VM observations are implementer-reported. (`docs/PLAN.md:19334`, `docs/trials/vm-stage1-acceptance.md:17`)
>
> ### P353 findings
>
> | Finding | Ruling at `bc29975` |
> |---|---|
> | **1. Pre-start** | **Partial.** The normal batch entry now reads the machine ID through control before `id -un`, passes the accepted identity to the installed reader, and carries the machine into the run. The regression covers an initially unknown, desk-local, unreadable, different, and matching machine. One interval remains. `check_machine` reads the current store digest **before** awaiting SSH and compares the reply to that saved value. If a concurrent capability re-check marks the binding non-current during the await, pre-start still sends `id -un`. The installed-reader gate comes later. Recheck the current machine/key pair after the awaited decision and before that first account send. Add the in-flight invalidation to the existing batch test. (`crates/ud-exec/src/run.rs:353`, `crates/ud-exec/src/prestart.rs:272`, `crates/ud-web/src/routes/monitoring.rs:1266`, `crates/ud-exec/tests/run_user.rs:4052`) |
> | **2. A40 tracked-account reads** | **Partial.** The cached control decision, current-digest comparison and tracked-login check cover entry to the unit and listener reads. Inside the listener read, `ss` and subsequent `/proc/<pid>/cgroup` requests can be separated by awaits. Their callback checks only run Stop/uncertainty. Loss of the tracked binding while `ss` is pending still admits the cgroup read, whose answer contributes to verification. Extend the existing regression to invalidate during `ss`, require zero subsequent account calls and leave the required listener evidence unavailable. (`crates/ud-exec/src/run.rs:4251`, `crates/ud-exec/src/run.rs:4818`, `crates/ud-adapters/src/checker.rs:3217`, `crates/ud-exec/tests/run.rs:8096`) |
> | **3. Account-operation admission** | **Partial, high priority.** `account_login` checks the accepted machine and key, and the follow-up correctly checks again between the `ud-xfer` release hash and exec probe. But the scoped npm registry fallback can send twice under one admission. The candidate fetch also reuses the login after awaiting the installed manifest. Most importantly, `desk_restore` gives the transfer code a callback that checks only run state. If the binding becomes non-current during transfer staging, the later rename can still be sent. Discard has the same callback. The existing regression invalidates at four outer boundaries and misses these inner ones. Hold each new account transport request to the accepted pair, including reconciliation and cleanup. Add a regression that invalidates after staging and observes zero rename or discard requests thereafter. (`crates/ud-exec/src/run.rs:4446`, `crates/ud-adapters/src/checker.rs:1860`, `crates/ud-exec/src/run.rs:4896`, `crates/ud-exec/src/run.rs:5121`, `crates/ud-exec/src/account_copy.rs:1263`, `crates/ud-exec/tests/run_user.rs:4554`) |
> | **4. Backup-source provenance** | **Closed for the durable source and Restore-entry finding.** The run records the accepted digest with its backup. The shared store gate covers takeover and row Restore, both offer and decision. Automatic Restore and reopened recovery check provenance before proceeding. A missing legacy field fails closed. The regression includes a matching-source recovery, a different source, a missing source, and an already reopened recovery. Account row Restore is currently ineligible for independent reasons. The mid-Restore admission defect is finding 3. (`crates/ud-exec/src/run.rs:5044`, `crates/ud-store/src/recovery.rs:545`, `crates/ud-exec/src/run.rs:5171`, `crates/ud-exec/src/run.rs:6354`, `crates/ud-exec/tests/run_user.rs:4262`) |
> | **5. Configured Pi identity** | **Closed for P353.** Validation rejects configured per-user `root` and the derived Pi name independently of separation metadata. The capability probe rejects the Pi name before using a per-user login. The checker distinguishes Pi’s home, an absent Pi account, and an unreadable account lookup on the control fallback. The enrolment, checker and zero-probe-call tests cover these changes. The legacy-record consequence and literal-root probe ordering need separate treatment below. (`crates/ud-core/src/enrolment.rs:522`, `crates/ud-adapters/src/checker/account.rs:124`, `crates/ud-core/tests/enrolment.rs:67`, `crates/ud-adapters/tests/checker_acquire.rs:4069`, `crates/ud-adapters/src/capability.rs:1985`) |
>
> ### Follow-ups and designer decisions
>
> - **Follower — accept.** Every launch, poll, stop and output fetch through the per-user follower goes through the held-identity check. Refusal before ledger admission can remain a refusal. Once admitted, *uncertain* is conservative even at launch. Sending a stop over a lost binding would itself violate the boundary. Accept leaving a previously stopped health unit stopped and reporting *backup failed, service not restarted*. (`crates/ud-exec/src/commands/bound.rs:332`, `crates/ud-exec/src/commands/follow.rs:238`, `crates/ud-exec/tests/run_user.rs:4658`)
> - **Restart — accept the identity decision, fix its timing.** Using the actual per-user login, requiring a recorded backup source, freshly checking it through control, and making the command uncertain on failure are all sound. There is a new deadline regression. `follow_again` starts the control SSH read with the full call timeout **before** the follower loads the persisted recovery bound. Even an expired row can start that read, and a silent control login can delay the uncertain disposition beyond `recover_by`. Apply the existing recovery bound to this preliminary read. Test an already expired row and a slow control reply with only a short interval remaining. **Open point (a):** unit-only coverage is acceptable for the identity decision. A13 exercised a real desk restart during apt. The specific deadline defect needs a regression before accepting the corrected account recovery path. (`crates/ud-exec/src/dispatch.rs:585`, `crates/ud-exec/src/dispatch.rs:601`, `crates/ud-store/src/runs.rs:116`, `crates/ud-exec/tests/run_user.rs:4817`)
> - **Protected names — accept the Pi derivation and early Pi refusal. Reject probing a literal `root` per-user login.** The name is already sufficient to reject the configuration. Today the per-user loop can run identity and user-manager commands directly through that login before validation. That conflicts with the root-channel table. Reject the known name before those calls and retain the numeric-UID check for aliases. Also narrow the follow-up claim: zero transport is proved for `capability::probe`; the full web enrolment performs quoting and identity probes through **control** first. The VM’s narrower claim of zero logins **as Pi** on the invalid enrolment is supported. Close literal-root ordering before real-host enrolment and include its zero-login control in the corrected A11 run. (`docs/DESIGN.md:18769`, `crates/ud-adapters/src/capability.rs:427`, `crates/ud-web/src/routes/monitoring.rs:844`)
> - **Ordinary Pi capability check, point (b) — accept the fixed desk probes, clarify the contract.** REQUIREMENTS reserves administrative authority for an owner-started incident. These unprivileged, predetermined probes confer no such authority on Pi. The retained Part 1 design explicitly calls for Pi’s login to answer `id -un` and records whether its user manager answers. The implementation can also read the user-manager version and linger state, which accounts for more than one login. The literal “nothing outside a grant” in §15.2.9 conflicts with this retained behavior. Clarify the narrow capability-probe exception and the trial description before first rollout. The observed counts are neither an incident grant nor evidence of a model-issued command. (`docs/REQUIREMENTS.md:381`, `docs/DESIGN.md:12880`, `docs/DESIGN.md:18772`, `crates/ud-adapters/src/capability.rs:1456`)
> - **Legacy Pi record, point (c) — accept refusing its authority, reject “enrol again” as an established remedy.** Wrapper replacement decodes the latest record before checking whether its wrapper even needs withdrawal. Validation of one formerly accepted record can roll back the entire transaction and propagate an error during server startup. Ordinary re-enrolment also calls `kept_roots`, which loads that same invalid current revision. A clean install avoids this path. Provide and test a supported recovery from a database containing an affected current revision before upgrading such an installation, and before first release. Test that other hosts lose old wrapper trust correctly and that the affected host can enrol again without hand-editing the database. (`crates/ud-store/src/enrolments.rs:412`, `crates/update-desk/src/main.rs:598`, `crates/ud-web/src/routes/monitoring.rs:1028`)
> - **A2 and UI copy — accept.** The first applicable refusal explains the actual decision. The corrected sentence identifies the two supported update families where the owner needs to understand a disabled action. It fits the UI rule. “Yet” and “so far” are redundant, a minor edit with no gate attached. (`crates/ud-core/src/update_row.rs:240`, `docs/trials/vm-stage1-acceptance.md:62`)
>
> ### VM evidence
>
> Credit the distinct desk/target topology, A17 on the desk itself, A1’s no-provider control, A5’s exact installed status, A10’s three re-signed refusals, A21’s recorded same-key renewal and different-key refusal, A11’s two Pi refusal points, and C1’s scoped Compose observation. A4/A16 and the supplementary account legs cover the successful install, actual `0022` mask, queued approval lapse, per-link Restore and move/back refusal. Both A40 outcomes are persuasive functional evidence, particularly the HTTP 200 from the wrong listener that still failed verification. The disclosed harness reruns do not reduce that credit. The trials file uses synthetic account, service and repository names. I found no private installation identifier there. (`docs/trials/vm-stage1-acceptance.md:29`, `docs/trials/vm-stage1-acceptance.md:61`, `docs/trials/vm-stage1-acceptance.md:85`, `docs/trials/vm-stage1-acceptance.md:107`)
>
> Four qualifications belong in the acceptance record.
>
> 1. **A2** gives a blanket POST result, but its system-context example specifically documents a **save-time** step-5 refusal. Preserve that result and identify the actual POST response for that leg, including whether it named the reader or refused an unavailable item. A save refusal alone does not establish the reason returned by POST. (`docs/trials/vm-stage1-acceptance.md:62`, `docs/DESIGN.md:19177`)
> 2. **A12** legitimately inherits the outlasting read, *overlapped* disposition, discarded publication and retry. The six-second observation on this build cannot independently establish those effects. **A20** likewise earns fail-closed credit for the `!` variant specifically through apt’s refresh refusal. (`docs/trials/vm-stage1-acceptance.md:72`, `docs/trials/vm-stage1-acceptance.md:80`)
> 3. **A40 ordering** is supported by the source, the regression and process accounting together. The VM directly recorded a control `cat` **ending** before the first recorded tracked-account process **ended**. It did not capture the pathname or process-start order, and the audit rule recorded nothing. Retain that distinction in the owner report. (`docs/trials/vm-stage1-acceptance.md:119`, `crates/ud-exec/src/run.rs:359`)
> 4. **Earlier `ud-read-helper`, point (d) — acceptable for functional credit.** The helper crate has no desk-crate dependency, its last source change predates the reported build, and the intervening lockfile change added a dependency edge to another crate. The trials record discloses reuse and reports staged hash checks. Describe this as one staged binary set with a reused helper. There is no independent byte-reproducibility result or separate VM blocker from that reuse. (`crates/ud-read/Cargo.toml:9`, `docs/trials/vm-stage1-acceptance.md:19`)
>
> ### Milestone gates
>
> | Milestone | What remains |
> |---|---|
> | **Stage 1 VM acceptance** | Close partial findings 1–3, test loss **between** account sends, settle the restart-bound regression, qualify A2 and A40, then apply the coordinator’s one-corrected-build ruling. Preserve prior functional credit and the expressly inherited A12 evidence. Batch 6 retains intermediate acceptance. (`docs/reviews/astra-p353.md:92`) |
> | **First real-server account update / first rollout** | Complete VM acceptance and the protected-root ordering fix. Close **C**, the lost wrapper-refusal diagnostic. Clarify the routine Pi probe. If the installation has an affected legacy record, establish recovery before upgrading it. Report the result and obtain the owner’s explicit go-ahead before touching a real server. (`docs/reviews/astra-p345.md:13`, `docs/REQUIREMENTS.md:160`) |
> | **First real-server system-package update** | The applicable rollout gates, corrected A40 admission, **B** on excluded-package loss in the recovery record, and remaining clock/timing cases. Both **D** paths retain their Stage 2 incident-login gate: failed-restart journal selection and delayed incident save after transport loss. The Compose 2.35.0 minimum-version presentation and forward-clock container case precede first real-server container enrolment. (`docs/reviews/astra-p340.md:35`, `docs/reviews/astra-p345.md:12`) |
> | **First release** | The re-signed A10 and matching A21 renewal-control evidence now earns credit. Finish legacy trust/remedy presentation and the supported legacy-enrolment recovery. Retain decision 57’s condition on ignored legacy execution tests. The signed container-item pre-start read gates the release enabling container-item Update. P352’s daily-health, approved-account prompt and scoped Batch 5/6 closures, and P353’s setter, migration 0060 and discovery-copy closures, stand. (`docs/reviews/astra-p352.md:63`, `docs/reviews/astra-p353.md:63`) |

## Part 2 — Coordinator's rulings

- **The checkbox:** *VM acceptance* is unticked, with the hold recorded
  under it.
- **Findings 1 to 3:** fix attempt 2, in one fresh implementer session.
  Each new account transport request is held to the accepted machine and
  key, including reconciliation and cleanup, with regressions that
  invalidate between sends. If any stays partial after this attempt, it
  goes to the issue resolver.
- **The restart deadline and the literal `root` ordering:** fix attempt 1,
  in the same session, before the run is repeated.
- **The routine Pi probe:** DESIGN and the trials record are clarified in
  the same session.
- **The legacy Pi-per-user record:** deferred, with its gate before
  upgrading an affected installation and before first release. A fresh
  installation does not reach it.
- **The gate sentence:** shortened in the same session.
- **The VM run:** repeated in full on the one corrected build, because the
  probe change reaches every enrolment and the admission changes reach
  every account path. A12's drain stays inherited from Batch 2. The A2
  system-context leg records its POST response, and the A11 run includes
  the literal `root` zero-login control.
- **Reads checked when they return** (added after fix attempt 2's first
  report): a read whose answer alone can produce a successful result, or
  choose what is installed or restored, with no further held send before
  that effect, re-checks the binding when it returns and is discarded if
  the binding no longer holds. Pre-start's installed read is one; closing
  it stays within fix attempt 2. Every other single-request read is
  listed against this rule, each one left unchecked naming the held send
  that follows it. That build carries the whole run again, with all four
  binaries fresh.
