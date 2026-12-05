# GPT-6.2 Astra review P350: Batch 6, approval and the per-account helper (not confirmed; six blocking findings)

- **Review:** GPT-6.2 Astra, round P350 (2026-11-24), in its own checkout of
  HEAD `12044f3`: Batch 6 of PLAN Task 33 (`f2e7abb..12044f3`), including
  the eight gates carried from Batch 5. Written by Opus 5.5 through helper
  sessions. Code read only; test counts and VM results are as the
  implementers reported them.
- **Verdict:** not confirmed. Batch 6 is held for six blocking findings:
  1. the version-1 `npm_global_install` can still run npm as the desk's own
     account on the desk's machine;
  2. the private-group parent rule can admit a directory a second account
     may write (an access ACL, or account records the check does not see);
  3. a desk-wide generation lets another host's re-check suppress a failed
     machine-id invalidation;
  4. a saved account helper can be used after the machine decision that
     allowed its staging no longer holds;
  5. an approval can match again after an edit is reverted or a record is
     restored, and a queued click accepts any matching command approval
     rather than the one frozen with it;
  6. scheduled system checks and daily health still use the stored
     enrolment after a destination change (DESIGN 2.1 item 13).
- **Should-fix:** offer validation for account and registry, the daily
  command-check wording and behaviour, and the step-8 command running before
  step 7 passes.
- **Notes:** custom steps and the 22 ignored tests (accepted, with refusal
  coverage kept), trust and Discover, dispatch configuration order,
  container pre-start and the capture's root reads.
- **Gates:** six of the eight carried Batch 5 gates close; the failed-probe
  and re-image gates stay partial. Earlier gates stand.

---

## Part 1 — Review text (P350)

> **P350 verdict — not confirmed.** Batch 6 fixes the dispatch outage, the npm bin-name lookup, and the premature service stop on Restore. The reported two-machine run also supplies the previously missing evidence that a real account update can complete through the owner's approval and preserve an unrelated bin link on Restore.
>
> I would hold the intermediate build. The version-1 executor can still install a package as the desk account. The new private-group rule can admit a directory another account may write. Machine freshness and approval withdrawal also have gaps on paths the successful VM runs did not exercise.
>
> References are relative to `update-desk/` at `12044f3`. This was a read-only source and test review of `f2e7abb..12044f3`. I changed no files, made no commits, and did not compile Rust. The 2,961 passes, 46 ignores, four skips, Clippy, release check, without-fix runs and VM outcomes are implementer-reported.
>
> **The eight carried gates**
>
> | Gate | Ruling | Implementation and regression evidence |
> |---|---|---|
> | Historical machine ID | **Closed** | `crates/ud-store/src/migrations/0054_machine_id_bound.sql:11` explicitly sets every migrated current flag to zero, including stores that already applied 0053. `crates/ud-store/src/host_lock.rs:1012` binds a subsequent current read to the trusted key. Migration and key-only change regressions are at `crates/ud-store/tests/clicks.rs:1447` and `crates/ud-store/tests/host_lock.rs:590`. |
> | Failed ID probe followed by another probe failure | **Partial** | `crates/ud-web/src/routes/monitoring.rs:1235` clears eligibility on the ordinary error path. `crates/ud-web/tests/capability.rs:637` covers it. The generation guarding that write is desk-wide, so an unrelated host's publication can suppress it. |
> | Sibling sharing a destination changes key | **Closed** | `crates/ud-store/src/host_lock.rs:483` propagates the conflict and loss of eligibility. `crates/ud-store/tests/host_lock.rs:531` covers the sibling and the lock. `crates/ud-web/tests/capability.rs:1281` covers refusal before installing a key beside an unresolved sibling. |
> | Re-image retaining the SSH key | **Partial** | Update and owner Restore check the fresh machine ID at `crates/ud-exec/src/run.rs:4133`. Their regressions are at `crates/ud-exec/tests/run_user.rs:3763` and `:5152`. Command checks also compare the fresh ID at `crates/ud-web/src/command_checks.rs:98`. An already-staged checker account can still be used without that comparison. |
> | Complete npm candidate bin names | **Closed** | `crates/ud-core/src/npm_bins.rs:61` constructs the exact version-document URL, `:94` checks package and version, and `:16` distinguishes a scalar from all keys of a table. The account's `node` reads it under the private command setup at `crates/ud-exec/src/driver.rs:840`. `crates/ud-exec/tests/run_user.rs:4962` covers the scalar, the `name` and `trustedPublisher` table, and wrong or absent documents. The three reported registry VM legs agree. |
> | Manifest validation before service action | **Closed** | The common Restore path validates the kept manifest, digest and complete path set through `crates/ud-exec/src/run.rs:4768` before `restore-stop` at `:4922`. Both entry points have refusal regressions at `crates/ud-exec/tests/run_user.rs:4841` and `:4883`. The separate restart-error regression is at `:5264`. |
> | npm private-directory cleanup | **Closed** | `crates/ud-exec/src/driver.rs:828` installs the exit and catchable-signal traps immediately after successful creation, before `cd` or config redirection. `crates/ud-exec/tests/npm_private_dir.rs:77` and `:97` cover setup failure, command failure and termination. The reported dash run found no leftover directory. |
> | Scheduled command re-check pinned to approval key | **Closed for key binding** | `crates/ud-web/src/scheduled.rs:683` uses `DeskCommands`. `crates/ud-web/src/command_checks.rs:64` obtains the approval enrolment's fingerprint, compares the currently trusted key and uses the pinned transport for both logins. Its regression is at `:358`. `crates/ud-web/src/pi_runs.rs:1135` separately tests selection from two keys for one destination. Approval lifetime is a separate finding below. |
>
> **Blocking findings**
>
> 1. **Version-1 `npm_global_install` still crosses the desk-account boundary.** `crates/ud-core/src/readiness.rs:102` admits the local built-in, `crates/ud-adapters/src/render/mod.rs:453` renders `npm install --global`, and the early executor refusal at `crates/ud-exec/src/lib.rs:1063` covers custom or unpinned steps. A valid legacy record can therefore run npm, including package lifecycle code, with the desk process's authority on its own machine. Freezing the artifact and obtaining owner approval do not change the execution identity. This violates 15.2.4 and the identity table in 15.2.9. The demonstrated path is local execution as the desk, rather than an observed invocation through a remote control login. Refuse the legacy method at readiness, approval of an already-rendered plan, and every start or resume entry for an already-approved batch, including supervised work. Test zero execution through those entries. **This precedes intermediate acceptance. Decision 57 can still remove the executor later.**
>
> 2. **A private primary GID does not establish exclusive directory write access.** `crates/ud-xfer/src/host.rs:344` accepts the group-write bit from the mode and a matching `private_gid`. `open_parent` applies that decision to ancestors and the immediate parent at `:485`. On a directory with a POSIX access ACL, those mode bits represent the ACL mask. A named second user can have effective write access while the owning group has no members. Even a correct account database gives the wrong answer in that case. The project explicitly recognizes access and default ACLs at `crates/ud-xfer/src/proto.rs:557`.
>
>    The account-file checks have independent limits. `crates/ud-xfer/src/host/private_group.rs:39` reads passwd, group and nsswitch, and `:106` checks filenames ending in `.group` or `.membership`. That excludes many ordinary shared-group configurations, but does not establish the absence of a group-password grant, a user record with that primary GID, a dynamic systemd user-database answer, or a process retaining a supplementary GID after membership was removed. Credentials or membership can also change after the request's one-time check. A directory descriptor helps identify the directory. It does not exclude a second writer inside it.
>
>    **Reject the relaxation as implemented.** Restore the fail-closed parent rule, or establish an enforceable exclusive-write boundary on every accepted path. A named-user ACL on an otherwise qualifying parent belongs in the regression suite. Keep `UMask=0022` on new units and `ud-xfer`. It cannot establish permissions on existing directories or revoke another process's rights.
>
> 3. **An unrelated host can preserve stale machine eligibility.** The generation read at `crates/ud-web/src/routes/monitoring.rs:964` is global. Enrolment advances it at `:899` and a successful re-check advances it at `:1230`. If host A's ID and clock reads fail while B publishes a re-check, A's error handler at `:1236` skips invalidation. No newer enrolment of A exists, yet A can still appear *different*. Guard invalidation with a per-host probe or identity generation. Test both orderings explicitly. B's successful publication must leave A unknown, and A's own superseding successful publication must survive the older failure.
>
> 4. **Strict staging protects installation of the helper, but a saved helper can outlive that machine decision.** `crates/ud-adapters/src/helper.rs:386` checks the machine, account-login key, fresh machine ID and UID before staging. The Stage route records successful accounts and forgets refused or departed ones at `crates/ud-web/src/routes/monitoring.rs:1413`. The ordinary checker later loads those saved helpers at `crates/ud-adapters/src/checker.rs:3291`. `crates/ud-adapters/src/checker/account.rs:157` accepts the saved entry, checks account identity and uses its login. The resulting target sets `account_context` at `:50`, which permits an installed program reader past the system-context refusal. That path does not require a fresh *different machine* decision. A re-image retaining the SSH key, account and cached helper can consequently reach an account checker read even though a subsequent Update would refuse. Bind helper use to current enrolment and machine identity, and check the machine before invoking an account program reader. Add an owner and scheduled re-check regression starting with a successfully staged helper, followed by a changed or unreadable machine ID.
>
> 5. **An old approval or click can regain authority after lapse.** `crates/ud-store/src/approvals.rs:59` reads the current catalog revision, but the binding returned at `:72` retains only the record content digest. `:86` selects approvals that have never been explicitly withdrawn. Editing a card and restoring its earlier contents, or removing it and restoring the same record, can make the old approval match again. DESIGN 15.2.3 requires lapse on every new revision of that card. An unrelated record edit or observation refresh should leave it live.
>
>    There is also an asymmetry between approval kinds. Origin uses the frozen approval ID and digest at `crates/ud-store/src/approvals.rs:95`. The run looks up **any currently matching** command approval at `crates/ud-exec/src/run.rs:4197` and `:4236`. A queued click can resume after its command approval is withdrawn and a new approval is issued for identical argv. Bind approvals to a durable per-record revision or invalidate them transactionally on a record change. Freeze the command approval ID and digest with the click and enforce them at pre-start, before install and in each sample. Test edit–revert, remove–restore, and withdraw–reapprove with the original click still queued. For a lapsed frozen check, keep the existing distinct outcomes for Update verification and Restore confirmation.
>
> 6. **Destination withdrawal is incomplete outside clicks.** The item and system click transactions compare the current destination at `crates/ud-store/src/clicks.rs:542` and `:940`. Ordinary scheduled card re-checks also have a useful prior guard. `crates/ud-adapters/src/checker.rs:3278` refuses a changed settings digest, which includes transport, address and port at `crates/ud-core/src/enrolment.rs:767`. Discovery permission and roots are cleared at `crates/ud-store/src/auth.rs:548`.
>
>    The system-vector path at `crates/ud-web/src/scheduled.rs:289` still pairs a current host specification with the stored enrolment. It hands them to a wrapper path that requests host facts and, with maintenance enabled, `AptRefresh` at `crates/ud-adapters/src/checker_root.rs:626` and `:640`. Daily health also reads the stored enrolment at `crates/ud-web/src/scheduled.rs:571`. A destination change can therefore initiate work using the former enrolment's capability. Whether a replacement answers depends on transport and wrapper credentials. DESIGN 2.1 item 13 requires withdrawal before such work is admitted. Provide one current-enrolment lookup for live operations, retaining revision lookup for historical evidence. Test a destination change, including changing it back, with zero maintenance, health, staging or discovery requests until fresh enrolment.
>
> **Other findings and rulings**
>
> | Severity | Ruling and required action |
> |---|---|
> | **Should-fix — approval offer validation** | Both routes require recent owner authentication, and the write is transactional. The store checks exact command argv, npm package and prefix. At `crates/ud-store/src/approvals.rs:164` it accepts any enrolled non-control account, and at `:186` any canonical registry URL for that package and prefix. It does not compare those fields with the observed offer the row actually presented. A stale or modified authenticated request can store an approval the page would not currently offer. Recompute the offer from current evidence in the transaction or validate a server-issued offer bound to that evidence. Add a test with a valid card digest and a different enrolled account or registry. |
> | **Should-fix — daily command check and assistant wording** | `crates/ud-core/src/approval.rs:158` promises an account command in the daily check. `crates/ud-web/src/scheduled.rs:555` limits daily health to apt. Scheduled card re-checks can execute the approved command, but do not supply the promised daily account-health outcome. Correct the copy before exposing it and meet the daily-health requirement before release, or record a design change. An assistant check without a command runner should continue to send no argv. For an already-approved card, show *Re-check required* rather than asking for approval again. |
> | **Should-fix — checker step order** | The desk's HTTP fetch correctly waits for step 7 to pass at `crates/ud-adapters/src/checker.rs:324`. The approved command is sent at `:319`, before that evaluation. Thus a card can run its health command during acquisition even if the acquired facts subsequently fail step 7. Apply the same prerequisite to the step-8 command. Test an approved card with failing step-7 facts and assert zero command invocations. |
> | **Note — custom steps, remedy obligations and the 22 ignores** | The refusal at `crates/ud-exec/src/lib.rs:1078` precedes the ordinary item claim, and `crates/ud-exec/tests/unpinned.rs:238` exercises a stored custom item with no host or fetch calls. Temporarily ignoring tests whose premise is successful entry into that retired custom-pair path is acceptable. They provide no passing coverage for the reachable npm built-in, supervised start, or shared stop and lease behavior. Keep active refusal coverage there and retain independent coverage for shared behavior until decision 57. A version-1 record with an open custom remedy should visibly remain unavailable. Approving its original method around the remedy would discard an outstanding obligation. |
> | **Note — trust and Discover** | Trusting or attesting a suggestion still changes catalog state, but does not make its custom reader or update step runnable. Keep the execution refusal. Gate the misleading trust affordance on release cleanup. The owner's npm and pip Discover refusal is consistent with the current lack of an account context. Keep it on the later list and show the reason when invoked. Neither warrants running a package manager through the control login. |
> | **Note — dispatch** | `crates/ud-web/src/lib.rs:459` installs `PiRuns` before creating the weak signer. The binary calls that builder at `crates/update-desk/src/main.rs:690`, after its other configuration builders, and starts dispatch at `:732`. The fix is sound for this order. `crates/ud-web/src/pi_runs.rs:1092` exercises the real builder and `start_pi_runs` and checks a task was returned. It does not enqueue a click. The reported VM clicks supply the missing end-to-end evidence. `Arc::get_mut` at `crates/ud-web/src/lib.rs:444` can still silently skip configuration if a future startup path takes a strong or weak reference too early. Make failure explicit or finish mutable configuration before sharing state. |
> | **Note — container pre-start and capture** | The container item pre-start path can wait until item Update is enabled. Gate that enablement on a test of the signed wrapper read. The C1 system-click run exercises a different path. For user-level capture, `crates/ud-exec/src/run.rs:2034` and `crates/ud-exec/src/commands.rs:999` route only the listed root reads through control and refuse other root verbs. `crates/ud-exec/tests/run_user.rs:4419` and the reported VM capture cover `host-facts`. They do not establish live `journal-read` or `proc-read` coverage. |
>
> **Remaining Batch 6 checks**
>
> - **Program-reader boundary.** The checker refusal is at `crates/ud-adapters/src/checker.rs:1140`. The shared classifier at `crates/ud-core/src/templates.rs:1526` includes owner-trusted custom readers. Discovery and exploration carry the system-context refusal at `crates/ud-adapters/src/discovery.rs:215` and `crates/ud-adapters/src/explore.rs:51`. A container card reads its image digest through sealed `compose-status` at `crates/ud-adapters/src/checker_root.rs:502`. The system-context step-5 failure and unknown scheduled result are appropriate. The outstanding boundary is admission to *account* context after staging.
> - **Post-install bins.** `crates/ud-exec/src/run.rs:4667` compares the installed manifest's names with the backup, and `:6250` feeds a mismatch into verification while excluding the fix loop. `crates/ud-exec/tests/run_user.rs:5033` includes a moved-version case that otherwise passes. Accept this safeguard. Restore may confirm the covered paths while the named extra link remains outside the backup. Preserve that fact in the outcome.
> - **Approval and lapse outcomes.** The actual route-to-click tests at `crates/ud-web/tests/pi_dispatch.rs:3955` and `:4171` are stronger than route-only tests. The owner approval itself starts no update. `crates/ud-exec/tests/run_user.rs:4325` and `:4501` distinguish a failed Update verification from a Restore that names and skips the withdrawn check. Accept those ordinary withdrawal paths, subject to the replacement-approval finding.
> - **15.5 gates and copy.** Unsupported methods, missing approvals, refused readers and excluded account updates flow through the row decision at `crates/ud-core/src/update_row.rs:563` and click re-evaluation at `crates/ud-store/src/clicks.rs:598`. A command check can become eligible under the later explicit approval ruling. DESIGN 15.5 still lists command checks categorically among unavailable features and should be reconciled. Firefighting and remote exploration have no Stage 1 Update action. The reported forged POSTs establish refusal for the tested rows. They do not establish that the separate legacy Review route enforces the same boundary. The updater limits at `crates/ud-core/src/update_row.rs:764` and removal of separation wording at `crates/ud-web/src/routes/monitoring.rs:959` fit the UI-copy rule. Keep the limits and actionable refusal reasons. Correct the inaccurate daily-check and approval prompts above.
> - **Step 8 and checker revision.** Accept the desk-originated HTTP fetch after steps 1–7, and the Compose judgment from the wrapper's acquired service evidence. The C1 report exercises the latter without Docker-group access for control. `checker-17` at `crates/ud-core/src/checker.rs:45` is appropriate for the changed evaluation.
> - **Present defects.** Item **3** is closed for outstanding system clicks, including the pre-run window, at `crates/ud-store/src/clicks.rs:886`. Item **7** is closed by current-catalog validation inside the scope transaction at `crates/ud-store/src/scope.rs:144`. Item **12** is closed by clearing permission and roots while retaining the denylist at `crates/ud-store/src/auth.rs:548`. Item **13** is **partial** as detailed above.
>
> **Gates by milestone**
>
> - **Before the full VM acceptance run:** close the six blocking findings and add the missing regressions. Keep the P349 approval-exposure gate in force for failed-probe invalidation and re-image account reads. Exercise the corrected directory rule on the default Debian prefix and observe the actual transient unit's mask and resulting file modes. A stand-in `systemd-run` test verifies the argument only.
> - **Before the first real-server account update:** the previous P346/P347 requirement for distinct-target A4, A16, a private home, real approvals, a real transient user unit, independent verification and preservation of an unrelated link has reported passing evidence for the reviewed build. Retain that credit. Repeat the affected legs once the directory and approval fixes change the exercised path. Run all A11 identity legs and both A40 tracked-account-service variants on two machines. A local refusal at step 5 cannot establish those outcomes. Complete VM acceptance and obtain the owner's go-ahead.
> - **Before the first release:** complete the re-signed A10 legs for changed verified keys, stanza digest and expiry, with the matching renewal control. Resolve daily account-health behavior, stale approval wording, offer validation, step-8 command ordering and legacy trust/remedy presentation. Carry the container item pre-start test to the release that enables that path. The successful A5, A8, C1 and A20 reports remain evidence for their exercised cases.
> - **Prior gates:** the six carried gates marked closed above can close at P350. The two partial gates remain open. P345's B and remaining timing cases still precede the first real-server system-package update, C precedes the first real-server rollout, both D paths precede Stage 2 incident logins, and the Compose minimum-version and forward-clock cases precede the first real-server container enrolment. P350 supplies no new evidence to retire those gates.

---

## Part 2 — Fix attempt 1

The coordinator sends all six blocking findings and the three should-fix
items to a fresh implementer session as fix attempt 1. Findings 3 and 4 are
the two carried gates Astra left partial. The defects it names (the
desk-wide generation, and reuse of a saved helper) are in Batch 6 code, so
they are counted from 1 here, with their lineage noted: P346 finding 2, the
resolver's deferral, then P350. A second failed attempt sends them to
escalation.

Rulings for the attempt:

- **Finding 2:** the coordinator's ruling 2(b) from the fifth Batch 6
  session (group write accepted on the account's private group) is
  withdrawn. The fail-closed parent rule returns. The refusal names the
  first unusable directory and the fix. `UMask=0022` stays on the desk's
  units and on `ud-xfer`. A default Debian prefix created with umask 0002
  therefore needs a one-time `chmod g-w` before its first account update.
  That is reported to the owner as a known limit. Any other way to accept
  such a prefix goes to Astra as a design question before it is built.
- **Finding 5:** approvals and queued clicks that exist when the fix's
  migration runs lapse. None comes out valid by backfill.
- **Order:** findings 1, 2, 6, 3, 4 and 5, then the step-8 command order,
  offer validation, and the daily-check and approval wording. Each is its
  own commit with the regressions Astra names, and each new safety test
  has a run with its fix disabled.
- **VM:** a short two-VM session runs before P351. The default prefix is
  refused with its reason and passes after the fix. The transient unit's
  real mask and the resulting file modes are observed. One approved Update
  and one Restore run through the changed approval path. The full VM
  acceptance run waits for Astra to confirm.
