# GPT-6.2 Astra review P351: fix attempt 1 for P350 (not confirmed; findings 4 and 6 partial)

- **Review:** GPT-6.2 Astra, round P351 (2026-11-24), in its own checkout of
  HEAD `3fd38f9`: fix attempt 1 for the P350 findings (`9ca8185..3fd38f9`,
  migrations 0057 to 0059). Written by Opus 5.5 through a helper session.
  Code read only, plus one run of migration 0059 against an in-memory
  SQLite database. Test counts and VM results are as the implementer
  reported them.
- **Verdict:** not confirmed. Batch 6 is still held.
  - **Closed:** P350 findings 1 (version-1 npm), 2 (writable parents),
    3 (the per-host generation) and 5 (approval lifetime).
  - **Partial after fix attempt 1:**
    - **Finding 4:** Stage can publish a helper binding read from a
      machine identity published during the staging. Preparation can pair
      one identity's helper with another's expected machine id. The fixed
      account readers (`id -un`, the user manager and listeners) can reach
      the account login before a fresh machine decision.
    - **Finding 6:** migration 0057 starts with no withdrawals, so a store
      moved away and back before the upgrade still looks current. The
      regression also needs a fixture where the withdrawal alone prevents
      the request.
- **Should-fix:** step 8 and offer validation are closed. The removal of
  the daily-check promise is accepted; DESIGN 15.2.3 and 15.2.7 are to be
  reconciled before release. The approved-card prompt is partial: it
  ignores a different observed account.
- **Accepted:** the two-name version-1 refusal, the 91 added ignores until
  decision 57, the first-directory refusal, and the explicit `Arc::get_mut`
  stop.
- **Gates:** seven of the eight carried Batch 5 gates are closed. The
  re-image gate stays partial under finding 4. Migration 0059 runs once
  through the runner but is not replay-safe, and a second normal reopen is
  untested. The PLAN VM checklist is to name A1 to A21 on two VMs. The P345
  and earlier gates stand.

---

## Part 1 — Review text (P351)

> **P351 verdict — hold Batch 6.** At `3fd38f9`, P350 findings **1, 2, 3 and 5 are closed**. Findings **4 and 6 are partial** after fix attempt 1. A concurrent capability re-check can associate a saved helper with a machine on which it was never staged. An upgraded store can also treat an enrolment withdrawn by a pre-upgrade destination change as current. Both precede intermediate acceptance and the full VM run.
>
> I reviewed the 22 commits in `9ca8185..3fd38f9` read-only and exercised migration 0059 against an in-memory SQLite database. I changed no files and did not compile Rust. The 2,878 passes, 137 ignores, four skips, lint and release checks, disabled-fix runs and two-VM results are implementer-reported. The only commit after the tested `e6ea073` changes PLAN. The intermittent `ud-root` test passed on the reported final run.
>
> **Blocking findings**
>
> **1. Version-1 execution — closed.** The renderer's built-in branch emits only `npm_global_install`. The other executable step it can produce is `custom_update@1`. Candidate, listing and verification probes are separate fields. Readiness refuses npm, approval checks the selected items of an already-rendered plan, and the same refusal precedes ordinary execution, supervised execution and recovery probes. For snapshots the product can produce, I accept the two-name decision. The shared executor still runs store claim and settlement logic. Its generic fallback would need review before anyone added a rendered step. Evidence at `crates/ud-adapters/src/render/mod.rs:453`, `render/unpinned.rs:147`, `crates/ud-core/src/readiness.rs:104`, `crates/ud-web/src/routes/review.rs:198`, `crates/ud-exec/src/lib.rs:1081`, `:1219`, `:1260` and `src/supervised.rs:422`.
>
> The active regressions cover readiness, old-plan approval, ordinary start, interrupted verification and supervised first step and takeover. I accept the 91 additional ignores until decision 57. Stop, revocation and the outstanding remedy still have active route tests using previously approved batches. The current executor and store retain separate claim, stop, recovery and quarantine tests. Evidence at `crates/ud-adapters/tests/render.rs:408`, `crates/ud-web/tests/review.rs:347`, `:465`, `tests/supervised.rs:208`, `:385`, `crates/ud-exec/tests/machine.rs:57`, `:86`, `tests/supervised.rs:122`, `crates/ud-store/tests/runs.rs:82` and `tests/run_record.rs:719`.
>
> **2. Writable parents — closed.** The immediate parent must belong to the account and have neither group nor other write. The ancestor walk checks every opened directory and preserves the existing root-owned sticky ancestor exception. The regression includes a named-user access ACL whose effective mask sets group write, an unsafe ancestor, and success after the write bit is removed with the ACL retained. **Keep the first-directory refusal.** It gives the owner an exact correction and stops traversal at the first boundary the helper cannot trust. Four corrections on a default Debian prefix are a known setup cost. The reported fifth click, actual unit mask `0022`, and resulting modes satisfy P350's targeted VM gate. Evidence at `crates/ud-xfer/src/host.rs:450`, `:471`, `:500`, `crates/ud-xfer/tests/helper.rs:581` and `docs/PLAN.md:18650`.
>
> **3. Failed machine probe — closed for the carried Batch 5 finding.** A re-check captures the host's generation and consults that same host's generation on failed publication under `host_ops`. Another host's publication can still invalidate the capability computation, but it can no longer suppress the failed host's loss of eligibility. The regression holds a probe open and exercises both orderings. A publication by B leaves A unknown. A newer successful publication by A survives the older failure. Evidence at `crates/ud-web/src/routes/monitoring.rs:1179`, `:1236`, `:1260`, `:1266` and `crates/ud-web/tests/capability.rs:732`.
>
> **4. Saved account helper — partial.** Binding to the enrolled account key and staged machine ID is the right design. A roots-only revision can safely retain that binding. Migration 0058 leaves historical helpers unbound, and ordinary sequential changes of machine or enrolled key exclude the saved row. The fresh control-login read also refuses a changed or unreadable ID before the private-home helper is used. The regressions cover those cases at `crates/ud-store/tests/host_lock.rs:1397` and `crates/ud-adapters/tests/checker_acquire.rs:3987`, `:4356`. Two interleavings remain:
>
> - **Stage can publish the wrong binding.** Stage captures identity A, validates the account and awaits the remote staging operation. Its final guard checks the host-edit generation and host specification. A capability re-check can publish identity B without changing either. The store setter then reads **B's** machine ID and current account key and writes them next to **A's** staging result. A later fresh read of B agrees with that row. Pass the identity and key actually checked into the write and compare them with current state in the publication transaction. A changed binding must require Stage again. Evidence at `crates/ud-web/src/routes/monitoring.rs:654`, `:1249`, `:1422`, `:1436`, `:1447`, `:1458` and `crates/ud-store/src/read_helpers.rs:80`.
> - **Preparation can mix two identities.** `prepare` retrieves the filtered helpers, releases the store connection, then reads the expected machine ID separately. A same-key re-image published between those reads yields A's helper with B as the expected fresh ID. The checker selects the helper by account name and compares the fresh read with B. Obtain the helper, enrolled key and expected machine ID from one consistent read, and carry that binding to use. Stage checks the configured login key at `crates/ud-adapters/src/helper.rs:389`. The use path should also detect a configured identity replaced at the same path. Evidence at `crates/ud-adapters/src/checker.rs:167`, `:3325`, `:3328`, `crates/ud-store/src/read_helpers.rs:124` and `crates/ud-adapters/src/checker/account.rs:176`, `:187`.
>
> For fix attempt 2, hold Stage across a same-host publication and force the preparation interleaving for owner and scheduled re-checks. Assert zero helper and installed-program requests on B until successful staging there. Retain the roots-only success control.
>
> The fixed account readers also need a ruling distinct from helper reuse. `id -un`, user-manager inspection and listener inspection can use the account login before a successful fresh-machine decision. They are bounded metadata reads, but they still contact an account on the wrong or unknown machine and can supply evidence from it. **Close this before the full two-VM identity acceptance run.** Gate admission to the account login and assert zero account-transport calls when the machine is changed, local or unreadable. Evidence at `crates/ud-adapters/src/checker.rs:2608`, `:2735`, `:2790`, `:2858`.
>
> **5. Approval lifetime and queued clicks — closed.** Catalog save withdraws approvals for changed or removed cards in its transaction. Restoring the card cannot revive the row. The click persists the command approval ID and digest, and the executor requires that exact pair at pre-start, before install and for command samples. A replacement approval for identical argv cannot resume the click. Update verification fails a skipped check, while Restore names and skips it. Evidence at `crates/ud-store/src/revisions.rs:195`, `src/approvals.rs:151`, `:201`, `src/clicks.rs:291`, `crates/ud-exec/src/run.rs:3427`, `:4174`, `:4227`, `:6160`, `:6203`. Regressions at `crates/ud-store/tests/clicks.rs:1733`, `:1794` and `crates/ud-exec/tests/run_user.rs:4347`, `:4420`, `:4572`.
>
> **0059 is once-only through the supported migration runner.** Its transaction commits the rebuild and `user_version` together, and store opening holds the instance lock. In SQLite I confirmed that first application retains IDs, preserves an earlier withdrawal timestamp and records a migration lapse for a previously live approval. Historical click rows stay intact. An older command click has no frozen command approval, so it fails closed. The raw SQL is **not replay-idempotent**. Running it a second time erased the first migration's lapse reason and lapsed an approval issued in between. Normal reopen skips it. The checked-in migration regression tests first application and the old origin approval. It does not test a second normal reopen. Evidence at `crates/ud-store/src/lib.rs:430`, `:447`, `:479`, `:563` and `crates/ud-store/src/migrations/0059_approval_lapse.sql:23`.
>
> **6. Destination withdrawal — partial.** For moves made on the new build, the catalog transaction records withdrawal. The live lookup checks the latest revision, its withdrawal and the current destination. Scheduled system-vector work, daily health, checker preparation, Stage and exploration use that decision. Moving back cannot revive a revision withdrawn by this code. Evidence at `crates/ud-store/src/revisions.rs:162`, `:188`, `src/enrolments.rs:551`, `:569`, `crates/ud-web/src/scheduled.rs:294`, `:579`, `src/routes/monitoring.rs:1362`, `crates/ud-adapters/src/checker.rs:3309` and `crates/ud-assistant/src/tools.rs:1428`.
>
> **0057 creates an empty withdrawal table on upgrade.** Consider a schema-56 store whose host was enrolled at A, moved to B, and moved back to A without fresh enrolment. Its latest historical enrolment still names A. After migration it passes both predicates in the live lookup. Stage's withdrawal guard consequently admits it as far as its other prerequisites permit. Preserve provably current enrolments and withdraw ambiguous ones, or require fresh enrolment for the ambiguous legacy state. Preserve historical revision lookup. Evidence at `crates/ud-store/src/migrations/0057_enrolment_withdrawals.sql:6`, `src/enrolments.rs:551`, `:569` and `crates/ud-web/src/routes/monitoring.rs:1362`.
>
> The existing move/back test is valuable. Its lookup assertion detects the missing withdrawal, and its fresh-enrolment control sends a request. **Add a fixture where withdrawal itself prevents a request**, including the schema-56 upgrade case. Keep the other admission prerequisites valid and assert zero maintenance, health, Stage and discovery requests until re-enrolment. The existing fixture disables helper configuration and clears machine identity on the move. Its unchanged request counts alone cannot establish that property. Evidence at `crates/ud-web/tests/pi_dispatch.rs:3663`, `:3706`, `:3722`, `:3737`.
>
> **Should-fixes and UI**
>
> | Item | Ruling |
> |---|---|
> | Step-8 command order | **Closed.** Acquisition evaluates step 7 before dispatching either the approved command or the HTTP check. The failing-service leg checks that no command runs. `crates/ud-adapters/src/checker.rs:328`, `:335`, `:347` and `crates/ud-adapters/tests/checker_acquire.rs:3947`. |
> | Offer validation | **Closed.** The immediate approval transaction recomputes the offer from the current record, enrolment and checker answer and compares both the binding and inputs. The regression substitutes another enrolled account and another registry. `crates/ud-store/src/approvals.rs:96`, `:231`, `:296` and `crates/ud-store/tests/clicks.rs:1665`. |
> | Daily check and approval wording | **Accept the Stage 1 behavior and the removal of the daily promise.** Scheduled card re-checks may run an approved command. The separate daily health pass is apt-only. DESIGN 15.5 now describes the approval gate correctly, but 15.2.3 still promises the daily command and 15.2.7 still promises a daily health outcome for every tracked item. Reconcile those provisions before release. `crates/ud-core/src/approval.rs:155`, `crates/ud-web/src/scheduled.rs:573`, `docs/DESIGN.md:18058`, `:18076`, `:18410`, `:19158`. |
> | Approved-card prompt | **Partial.** Re-check is appropriate when the account could not be established. However, `command_approved` ignores the bound **account even when current evidence establishes a different one**. Ownership can move between two already-enrolled accounts without changing the card or enrolment revision. The row can then say "You approved" and promise that Re-check runs the command, while the exact-account runner refuses it and the offer logic requests fresh approval. Prefer the exact observed account when known. For missing identity, "Re-check required" avoids promising execution. Add the two-enrolled-account case beside the unread-identity test. `crates/ud-core/src/update_row.rs:618`, `:787`, `:802`, `:823`, `:835` and `crates/ud-core/tests/update_row.rs:937`. |
> | `Arc::get_mut` | **Accepted.** An incorrectly ordered builder now fails explicitly at configuration time. The existing normal-start dispatch test covers the production ordering. A dedicated test of the `expect` adds little. `crates/ud-web/src/lib.rs:438`, `:451` and `src/pi_runs.rs:1093`. |
>
> The directory correction, approval warning and refusal reasons convey consequences or an owner action. They fit the UI-copy rule. The remaining copy defect is the inaccurate promise on the approved-card row.
>
> **Milestone gates**
>
> - **Intermediate build and approval exposure.** Hold Batch 6 for F4 and F6 fix attempt 2. Of the eight carried Batch 5 gates, seven can now close. Historical machine-ID invalidation, sibling key conflict, complete npm bin names, manifest validation before service action, npm private-directory cleanup and scheduled approval-key binding retain P350 closure. F3 closes the failed-probe gate. The P349 re-image gate remains partial under F4. Batch 5 retains its earlier intermediate acceptance.
> - **Before full VM acceptance.** Confirm F4 and F6, including their concurrency and upgrade regressions, and guard the fixed account readers. Run **A1–A21 on two disposable VMs**. Correct the stale one-VM A1–A20 checklist at `docs/PLAN.md:18688`. DESIGN includes A21 at `docs/DESIGN.md:19191`. Retain the reported default-prefix, transient-mask, Update, queued-lapse and unrelated-link Restore evidence for the paths it exercised.
> - **Before the first real-server account update.** Complete VM acceptance, all A11 identity legs and both A40 tracked-account-service variants on distinct machines. Retain P346/P347 credit for A4, A16, the private home, real approval, transient user unit, independent verification and per-link Restore. Repeat the affected account legs on the corrected helper path, then obtain the owner's go-ahead.
> - **Before first release.** Complete re-signed A10 for changed verified keys, stanza digest and expiry with the matching renewal control. Resolve the daily-health contract and approved-account prompt, and finish legacy trust/remedy presentation. The container item pre-start signed-read test remains a gate for the release that enables item Update there. A5, A8, C1 and A20 retain credit for their reported cases.
> - **P345 gates remain.** B and remaining timing cases precede the first real-server system-package update. C precedes the first real-server rollout. Both D paths precede Stage 2 incident logins. Compose 2.35.0 minimum-version and forward-clock cases precede the first real-server container enrolment.

---

## Part 2 — Fix attempt 2

The coordinator sends findings 4 and 6 to a fresh implementer session as
fix attempt 2. A further failure on either goes to escalation under the
owner's rule of 2026-11-21. Fix attempt 2 also covers:

- the fixed account readers named under finding 4;
- the approved-card prompt;
- a second-reopen test for migration 0059;
- the PLAN VM checklist (A1 to A21 on two VMs);
- the DESIGN 15.2.3 and 15.2.7 wording on the daily check.

A short two-VM session repeats the account legs on the corrected helper
path before P352.
