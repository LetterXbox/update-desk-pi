# GPT-6.2 Astra review P357: P355 fix attempt 2 and the Stage 1 VM acceptance run on `d9030b2`'s build (VM acceptance passes; the restart deadline closed)

- **Review:** GPT-6.2 Astra, round P357 (2026-11-26), in its own checkout of
  HEAD `67e8ff6`. It covers `7c2ca89..67e8ff6`: P355 fix attempt 2 and the
  trials record of the whole run on `d9030b2`'s build. The code was written
  by Opus 5.5 through a helper session. Code read only; the checks, the
  without-fix runs, the binary hashes and the VM results are as the
  implementer reported them.
- **Verdict:** Stage 1 VM acceptance passes at this HEAD, and the ticked
  checkbox is supported, with A12's drain inherited from Batch 2.
- **After P355 fix attempt 2:**
  - **The restart deadline — closed as raised.** The preliminary machine
    read has one deadline across the master lock, master setup, attach and
    direct fallback. The timeout cannot pre-empt the synchronous steps on
    that path (the socket probe, the opening guard's wait, the store read
    and the *uncertain* write), so this is not a hard wall-clock guarantee.
  - **The tracked-service regression and PLAN's rationale — accepted.**
  - **"Cleanup was not confirmed" and the held-transport text —
    accepted.** The unchanged return-check wording still needs
    qualification: the version and listener reads say "nothing more was
    read" when the desk only discarded the answer, the listener's "nothing
    was read" is too broad for a multi-request operation, and `bound.rs`'s
    `run` doc overstates sub-path (a).
- **Designer's calls:** the in-place PLAN correction is accepted. The root
  discard's *still on the host* is not: the wrapper can remove a sibling
  and then return a sealed refusal, so it should say "Cleanup was not
  confirmed" too.
- **Also ruled:** the follower's own calls after a restart are a separate
  timing case, non-blocking for VM acceptance and the first account
  rollout. The recurring `ud-root` failure is in the test fixture's
  observation of the child, before the behaviour under test.

## Part 1 — Review text (P357)

> **P357 verdict at `67e8ff6` — close the P354 restart finding and accept Stage 1 VM acceptance.** The preliminary machine read now has one deadline across SSH setup, attach, and fallback. The evidence supports the ticked VM checkbox with the recorded A12 inheritance. The first real-server rollout still requires closure of C and the owner’s go-ahead.
>
> I would correct two statements in the record. A Tokio timeout cannot preempt every synchronous operation on this path. Also, a sealed root-discard refusal can arrive **after** the wrapper removed a sibling, so “still on the host” is too strong.
>
> | Item | Ruling at HEAD |
> |---|---|
> | 1. Restart deadline | **Closed for the finding as raised.** An expired row skips the control read. A live row gives the whole preliminary decision its remaining budget. Timeout goes straight to *uncertain*, and a successful decision gets a second deadline check before account following. The paused-clock regression is sufficient for this scope. (`docs/reviews/astra-p354.md:65`, `crates/ud-exec/src/dispatch.rs:600`) |
> | 2. Follower’s own calls | **Separate, non-blocking for VM acceptance and first account rollout.** Carry it under the existing clock/timing gate before the first real-server system-package update. The first account poll can establish its own master. Poll, stop, output and root sends can delay the disposition, but the common return check discards a late answer. (`crates/ud-exec/src/commands/bound.rs:317`, `crates/ud-exec/src/commands/follow.rs:287`, `crates/ud-exec/src/commands/follow.rs:454`, `crates/ud-exec/src/commands/follow.rs:569`) |
> | 3. Tracked service | **Accept the regression and corrected rationale.** The fixture skips the backup’s matching read and invalidates during verification’s state read. The test checks zero later calls as that account, unavailable service evidence with the machine-loss reason, and an outcome other than *updated*. A passing sample can exit immediately, the final package look reads packages, and the final Compose look filters out ordinary services. (`crates/ud-exec/tests/run_host/fixture.rs:903`, `crates/ud-exec/tests/run.rs:8259`, `crates/ud-exec/src/run.rs:7214`, `crates/ud-exec/src/run.rs:7687`, `docs/PLAN.md:19611`) |
> | 4. Copy and held-transport docs | **Accept the changed copy.** “Cleanup was not confirmed” answers the owner’s question after a verified Restore. “The desk withheld the next request” identifies the desk’s decision without adding a label or claiming knowledge of a previous submission. The held-transport overview correctly identifies handoff and return as the observations. Some unchanged wording still needs qualification, detailed below. (`crates/ud-exec/src/commands.rs:363`, `crates/ud-exec/src/run.rs:5485`, `crates/ud-exec/src/run.rs:5192`, `crates/ud-exec/src/run.rs:5231`, `crates/ud-exec/src/held.rs:1`) |
> | 5. Designer’s calls | **Accept the in-place PLAN correction. Request a correction to root-discard copy.** PLAN records where and why the earlier principle changed. Read “once the run has lost it” as *once the run observes loss*, consistent with P356(b). The root wrapper can remove an entry and subsequently return a refusal. Use “Cleanup was not confirmed” there too. (`docs/PLAN.md:19388`, `docs/PLAN.md:19735`, `crates/ud-root/src/paths.rs:1489`) |
> | 6. `ud-root` failure | **Classify as a recurring fixture failure.** The panic is in the harness’s attempt to acquire the child by token, before it kills the parent or invokes the session sweep under test. The source supports a timing explanation, but the panic alone does not identify the failed syscall. (`crates/ud-root/tests/root_ns.rs:21293`, `crates/ud-root/tests/root_ns.rs:21430`, `crates/ud-root/tests/root_ns.rs:21520`) |
> | 7. VM evidence | **Accept.** The record identifies one freshly built four-binary set, twenty sessions plus one rerun, desk managing target, and A17 on the desk. I found no private installation identifier in the trials record. A13’s apt restart meets the VM case. The account-command restart deadline has source and unit-test coverage, an evidence limit the record expressly discloses. (`docs/trials/vm-stage1-acceptance.md:19`, `docs/trials/vm-stage1-acceptance.md:83`, `docs/trials/vm-stage1-acceptance.md:177`, `docs/reviews/astra-p354.md:65`) |
> | 8. Gates | **VM acceptance passes.** Keep the account rollout, system-package, incident-login, container and release gates at their respective milestones below. P356 deferred both P353 sub-paths to first release. (`docs/reviews/astra-p355.md:68`, `docs/reviews/resolver-p353-1-3.md:139`) |
>
> **What the deadline actually cancels.** `follow_again` obtains a pinned transport for this row. Production constructs a new `PinnedSsh`, and `with_mux()` initializes fresh master state. The preliminary check makes one `cat /etc/machine-id` call through control. The two-second grace reap requires finding this transport’s own previously registered master. That branch is unreachable on this first read. The direct retry constructs a direct command without re-entering master lookup. This conclusion applies to the preliminary read specifically. (`crates/ud-exec/src/dispatch.rs:578`, `crates/ud-web/src/pi_runs.rs:250`, `crates/ud-web/src/pi_runs.rs:827`, `crates/ud-adapters/src/transport/ssh.rs:373`, `crates/ud-exec/src/run.rs:359`, `crates/ud-adapters/src/transport/ssh.rs:658`, `crates/ud-adapters/src/transport/ssh.rs:917`)
>
> The master-start lock is awaited, the 15-second setup loop yields at its 50 ms sleep, and both the attach and direct command await `process::run`. Its pipe reads and child exit wait are asynchronous. Outer cancellation drops the local SSH command child with `kill_on_drop(true)`. It does **not** execute the inner timeout’s explicit process-group-kill branch. An opening master has a different guard that kills and synchronously waits for that child. An already registered master is closed by transport drop, with graceful exit and reaping on a separate thread. None of these paths promises to retract a control-side `cat` already submitted. (`crates/ud-adapters/src/transport/ssh.rs:690`, `crates/ud-adapters/src/transport/ssh.rs:738`, `crates/ud-adapters/src/transport/ssh.rs:901`, `crates/ud-adapters/src/transport/process.rs:58`, `crates/ud-adapters/src/transport/ssh.rs:882`, `crates/ud-web/src/pi_runs.rs:102`, `crates/ud-adapters/src/transport/ssh.rs:388`)
>
> Accordingly, **the named silent-login waits are covered, but “every wait is cancellable” is false literally**. The readiness probe uses synchronous Unix-socket `connect`, the opening guard calls synchronous `wait`, and the machine decision reads the store through a synchronous mutex. Recording *uncertain* also requires a store write. The fix removes the extra master-setup and retry budgets that P354 identified. It does not establish a hard wall-clock guarantee for cleanup and ledger publication. (`crates/ud-adapters/src/transport/ssh.rs:738`, `crates/ud-adapters/src/transport/ssh.rs:882`, `crates/ud-exec/src/run.rs:343`, `crates/ud-store/src/host_lock.rs:543`, `crates/ud-store/src/lib.rs:717`, `crates/ud-exec/src/dispatch.rs:535`)
>
> The regression exercises the real `follow_again` entry point with 300 ms left. One fake spends two seconds in setup. The other would spend the supplied timeout twice. With the outer timeout enabled, cancellation can occur during the first simulated attempt, so that leg proves the **aggregate budget** without proving a live OpenSSH fallback launched and was killed. The test checks the account call count, deadline and persisted uncertain state. The production trace supplies the cancellation and child-ownership evidence the fake cannot supply. (`crates/ud-exec/tests/run_user.rs:5148`, `crates/ud-exec/tests/run_user.rs:5355`, `crates/ud-exec/tests/run_user.rs:5392`, `crates/ud-exec/tests/run_user.rs:5410`)
>
> **Remaining wording.** A pre-request refusal can accurately describe the particular read the desk withheld. A return check can establish only that it discarded the answer. The pre-start installed reader already distinguishes those cases. The version and listener paths still use “nothing more was read” on return, which an owner could reasonably read as a statement about the host. Use the existing “the read … is not used” wording there. The listener’s “nothing was read” is also too broad for a multi-request operation if admission fails after an earlier read. The `unheld` doc is accurate from the observed refusal forward. The `bound.rs` `run` doc’s “nothing is sent once it no longer holds” overstates sub-path (a) unless qualified as a refusal **at admission**. These are wording corrections within the accepted deferral. (`crates/ud-exec/src/run.rs:9004`, `crates/ud-exec/src/run.rs:3341`, `crates/ud-exec/src/run.rs:3402`, `crates/ud-exec/src/run.rs:4876`, `crates/ud-exec/src/commands/follow.rs:236`, `crates/ud-exec/src/commands/bound.rs:339`)
>
> **Root discard has a concrete counterexample.** An uncertain root command does halt the run, as the designer says. But `retire` removes the sibling **before** syncing its parent and clearing the record. Either later operation can fail. `discard` returns that failure in its outcome, `verb_ok` recognizes the refusal, and the desk then prints “still on the host.” Even one sibling suffices to contradict the sentence. Verified Restore can stand with the same qualified cleanup note as the account path. (`crates/ud-exec/src/run.rs:2297`, `crates/ud-root/src/paths.rs:1489`, `crates/ud-root/src/paths.rs:2391`, `crates/ud-exec/src/run.rs:779`, `crates/ud-exec/src/run.rs:5505`)
>
> **The recurring Bwrap panic.** The inner shell prints its PID, creates the marker, then immediately execs `sleep`. The harness opens a pidfd and reads `/proc/<pid>/environ`. It retries an empty read, but a read error returns `None` immediately. At the reported panic, the parent is still alive and the `(swept, live)` assertion has not run. This locates the failure in test observation. The three isolated passes and full rerun are consistent with that diagnosis. They cannot distinguish an environment-read failure, pidfd failure or missing token in the original run. (`crates/ud-root/tests/root_ns.rs:21430`, `crates/ud-root/tests/root_ns.rs:21293`, `crates/ud-root/tests/root_ns.rs:21520`)
>
> **VM qualifications.** A2 separates the step-5 save refusal from the POST response for the absent record. A12 inherits the drain, overlap, discarded publication and retry from Batch 2. A20 credits `!` through apt’s refresh refusal. A40 establishes process **end order** only, with no events from either audit rule. The incomplete A2 `pip` leg received credit on its same-build rerun. These qualifications preserve the scope of the one-build evidence. (`docs/trials/vm-stage1-acceptance.md:72`, `docs/trials/vm-stage1-acceptance.md:82`, `docs/trials/vm-stage1-acceptance.md:90`, `docs/trials/vm-stage1-acceptance.md:152`, `docs/trials/vm-stage1-acceptance.md:177`)
>
> | Milestone | Remaining gate |
> |---|---|
> | **Stage 1 VM acceptance** | **Satisfied at this HEAD** on the reported VM evidence and scoped source review. Batch 6 retains its intermediate acceptance. (`docs/PLAN.md:19805`) |
> | **First real-server account update / rollout** | Close **C**, the lost wrapper-refusal diagnostic. Report the VM result and obtain the owner’s explicit go-ahead. An upgrade with a legacy Pi-per-user record also needs demonstrated supported recovery, withdrawal of old wrapper trust for other hosts, and re-enrolment without database editing. That condition applies to affected installations. (`docs/reviews/astra-p355.md:68`) |
> | **First real-server system-package update** | Meet rollout gates, retain A40 admission, close **B** on excluded-package loss in the recovery record, and resolve the remaining clock/timing cases, including the common follower overrun. **D** retains its own gate before Stage 2 incident logins for failed-restart journal selection and delayed incident save after transport loss. Before first real-server **container enrolment**, settle Compose **2.35.0** minimum-version presentation and the forward-clock container case. C1 ran **2.35.1**. (`docs/reviews/astra-p355.md:68`, `docs/PLAN.md:19756`, `docs/trials/vm-stage1-acceptance.md:59`) |
> | **First release** | Close P353 (a), submission after handoff during a lost binding, and (b), loss and restoration of the same binding inside one await. Finish legacy trust/remedy presentation and tested Pi-per-user recovery. Decision 57’s ignores depend on retiring the legacy executor and retaining active coverage for reachable refusals and shared behavior. The signed container-item pre-start read gates the release that enables container-item Update. The ordinary release checklist still applies. (`docs/reviews/resolver-p353-1-3.md:139`, `docs/reviews/astra-p355.md:68`, `docs/PLAN.md:20167`) |
>
> I reviewed `7c2ca89..67e8ff6` read-only. Git confirms that only the plan and trials record changed after `d9030b2`. Clean fmt, clippy and release checks, **2,904 passed, 0 failed, 137 ignored and four skipped** on rerun, the initial and isolated `ud-root` results, the disabled-fix outcomes, binary hashes and byte identity, and all VM observations are **implementer-reported**. I did not independently execute or verify those runs or artifacts. (`docs/PLAN.md:19765`, `docs/trials/vm-stage1-acceptance.md:19`)

## Part 2 — Coordinator's rulings

- **Stage 1 VM acceptance:** passed at `67e8ff6` on `d9030b2`'s build. The
  checkbox stays ticked. The acceptance rests on Astra's source read and on
  runs the implementer reported.
- **The restart deadline:** closed as raised, after fix attempt 2. PLAN's
  description is to say that the deadline covers the named waits, not
  every synchronous step.
- **The follower's own calls after a restart:** a separate timing case,
  deferred with the clock and timing cases before the first real-server
  system-package update.
- **Before the first real-server rollout, in one round on one build:**
  - **C** (P337-7, the wrapper's refusal code lost when it exits 1):
    deferred after two attempts and the resolver (`resolver-p339.md`); this
    is attempt 3, which closes the deferral before its gate. If Astra still
    finds it partial, the owner decides whether the rollout waits.
  - **The root discard's cleanup note:** "Cleanup was not confirmed", as on
    the account path. The cleanup wording was raised at P355 and attempt 1
    changed only the account path, so this is attempt 2.
  - **The return-check wording family:** every reason that says "nothing
    more was read" or "nothing was read" after a return check, and
    `bound.rs`'s `run` doc, says only what the desk withheld or did not
    use.
  - **The `ud-root` fixture** (test only): the child's environment read
    retries a read error as it already retries an empty read.
  - **The whole VM run** repeats on that build, so the build that first
    reaches a real server is the one the VMs exercised.
- **The owner's go-ahead** comes after that round passes Astra's review,
  and applies to that build.
- **Gates:** as Astra's milestone table. The legacy Pi-per-user recovery
  gate applies to an upgraded installation that holds such a record.
