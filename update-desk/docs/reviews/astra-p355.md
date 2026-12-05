# GPT-6.2 Astra review P355: P354 fix attempt 2 and the repeated Stage 1 VM acceptance run (VM acceptance open; findings 1 to 3 to the resolver)

- **Review:** GPT-6.2 Astra, round P355 (2026-11-25), in its own checkout of
  HEAD `a69fbdd`. It covers `9d2702f..a69fbdd`: P354 fix attempt 2, the
  return-check commits, and the trials record of the whole run on
  `a388e97`'s build. The code was written by Opus 5.5 through a helper
  session. Code read only; the checks and VM results are as the implementer
  reported them.
- **Verdict:** Stage 1 VM acceptance stays open and the ticked checkbox is
  not supported. Batch 6 keeps its intermediate acceptance. The run keeps
  its functional credit on one binary set built fresh from `a388e97`, with
  A12's drain inherited.
- **After fix attempt 2:**
  - **P353 findings 1 to 3 — partial.** They share one defect below the
    executor's checks: `HeldTransport` checks admission once and then
    awaits the SSH transport, which can wait on the master lock, open a
    master, and after an attach failure that sent nothing, retry as a
    direct login, with no binding check before that submission. A request
    already handed to SSH can therefore start its remote command after the
    loss, including a mutating transfer.
  - **The restart deadline — partial.** The master lock, master setup and
    the direct fallback are outside the bound `follow_again` passes, so a
    silent login can still delay *uncertain* past `recover_by`; the fake
    cannot show it.
  - **The literal `root` ordering — closed.** P353 findings 4 and 5 keep
    their closures.
- **Also noted:** a binding that is lost and restored to the same digest
  inside one await passes the return check, so pre-start can still end
  *already up to date*; the read inventory is right at the executor level
  but not as an account-send audit; the dropped tracked-service leg should
  come back with PLAN's rationale corrected; a first discard that may have
  run is reported as "Cleanup was not confirmed".
- **Accepted:** *failed, restored* standing after verification, discarding
  late answers, the four changed expectations, DESIGN 15.2.9's routine Pi
  probe reads, both shortened sentences, and the trials record's four
  qualifications.

## Part 1 — Review text (P355)

> **P355 verdict at `a69fbdd` — keep Stage 1 VM acceptance open.** The trials record supports a full functional run on one corrected binary set, with the agreed A12 inheritance. It does not support the ticked acceptance checkbox. P353 findings 1–3 are **partial after fix attempt 2**. They share one production defect below the executor’s new checks. The restart deadline is also **partial**. The literal-`root` ordering is **closed**. P354 Part 2 sends findings that remain partial at this point to the issue resolver. (`docs/reviews/astra-p354.md:95`)
>
> | Finding | Ruling at HEAD |
> |---|---|
> | **P353-1 · Pre-start** | **Partial.** The original control-read race is fixed. After the control reply, pre-start reads the accepted machine/key pair before calling `id -un`. The installed read checks admission and checks its answer before it can produce *already up to date*. But the first `id -un`, and a request made by the installed reader, can still be submitted by SSH after the binding becomes non-current during connection setup or attach failure. (`crates/ud-exec/src/prestart.rs:274`, `crates/ud-exec/src/run.rs:8982`, `crates/ud-adapters/src/transport/ssh.rs:901`) |
> | **P353-2 · A40 tracked account** | **Partial.** The executor now rejects an `ss` answer returned under a lost binding and holds each subsequent cgroup read. The regression checks zero subsequent account calls, including when the machine later becomes current again. A tracked service or listener request already handed to SSH can nevertheless start its remote command after the loss. (`crates/ud-exec/src/held.rs:146`, `crates/ud-exec/src/run.rs:4859`, `crates/ud-exec/tests/run.rs:8237`, `crates/ud-adapters/src/transport/ssh.rs:960`) |
> | **P353-3 · Account operations** | **Partial, safety-significant.** Credit the gates between npm fallback and candidate requests, the version return check, and the Restore/discard callbacks. Reconciliation and cleanup use the account transfer transport. The gap now lies *inside* a single admitted call. It reaches follower polls and can reach a mutating transfer. Streamed transfers do not replay after a failed attach, but they still await SSH setup before starting the stream. Rejecting a late answer cannot undo a rename or discard already sent. (`crates/ud-exec/src/run.rs:3357`, `crates/ud-exec/src/run.rs:4893`, `crates/ud-exec/src/run.rs:5184`, `crates/ud-exec/src/run.rs:5229`, `crates/ud-exec/src/commands/bound.rs:350`, `crates/ud-adapters/src/transport/ssh.rs:840`) |
> | **P354 · Restart deadline** | **Partial.** An already expired row is refused. For a live row, `follow_again` passes `min(call_timeout, left)` to the control read and checks again before following. Production SSH can first wait on the master lock and spend up to 15 seconds opening a master. The command timer starts afterward. A failed attach can spend the supplied timeout again on a direct login. Thus a silent login can still delay *uncertain* past `recover_by`. The fake advances its clock by at most the supplied timeout, so the slow-read test cannot detect this. Bound the **whole preliminary read** and cover delayed master establishment. (`crates/ud-exec/src/dispatch.rs:599`, `crates/ud-adapters/src/transport/ssh.rs:690`, `crates/ud-adapters/src/transport/ssh.rs:727`, `crates/ud-adapters/src/transport/ssh.rs:918`, `crates/ud-exec/tests/run_user.rs:5114`) |
> | **P354 · Literal `root`** | **Closed.** The capability probe checks the configured per-user names before transport, using the same root/Pi rule as enrolment validation. A11 reports a successful preparatory root login, then zero root logins during refusal. The four control logins belong to the enclosing web enrolment. P353-4 backup provenance and P353-5 configured Pi identity retain their prior scoped closures. (`crates/ud-core/src/enrolment.rs:124`, `crates/ud-adapters/src/capability.rs:398`, `docs/trials/vm-stage1-acceptance.md:109`, `docs/reviews/astra-p354.md:24`) |
>
> **The production send boundary.** The web dispatcher constructs a pinned SSH transport with multiplexing enabled. `HeldTransport::run` checks admission once and awaits the inner transport. Inside that await, an attach failure known to have sent nothing makes `ssh_run` open a direct login and submit the command. There is no binding check between the failed attach and that submission. This is a concrete second attempt, even with the binding continuously non-current throughout the retry. It is sufficient to withhold sign-off without assuming a machine changed twice or guessing what happened on the VMs. Preserve SSH multiplexing, carry admission to the actual SSH submissions, and exercise both delayed master setup and direct fallback in the regression. (`crates/ud-web/src/pi_runs.rs:828`, `crates/ud-exec/src/held.rs:213`, `crates/ud-adapters/src/transport/ssh.rs:909`)
>
> **Returned answers and terminal outcomes.** For a binding that is **still lost at the return check**, I found no path from that per-user answer alone to *updated*, *already up to date*, or *restored*. The ordinary, input and streaming requests discard it. The separate installed readers check it, and Restore verifies before cleanup. There is a narrower limit to that conclusion. A failed probe can clear currentness and a successful probe can restore the same digest. The gates compare the current pair, and the sticky refusal records only a loss the executor observes. If both transitions occur inside one await, the answer can pass. In particular, the pre-start account-evidence path can then end *already up to date*. The evidence supports rejection on observed loss. It does not establish uninterrupted binding throughout an in-flight read. (`crates/ud-exec/src/held.rs:172`, `crates/ud-exec/src/commands.rs:371`, `crates/ud-web/src/routes/monitoring.rs:1249`, `crates/ud-store/src/host_lock.rs:437`, `crates/ud-exec/src/prestart.rs:379`)
>
> **Read inventory and designer decisions**
>
> - **Unchecked returns.** PLAN identifies the executor-level exceptions correctly. A matching pre-start `id -un` leads to the gated installed read. Follower launch leads to polling, stop leads to another poll, and a successful finished poll leads to the held output request. Normal item success still requires verification. After restart the command can finish while the run remains uncertain. These exceptions are defensible under P354’s *item-result* rule. The inventory is incomplete as an account-send audit because the named next request can itself contain the unchecked SSH submission described above. (`crates/ud-exec/src/prestart.rs:291`, `crates/ud-exec/src/commands/follow.rs:290`, `crates/ud-exec/src/commands/follow.rs:428`, `docs/PLAN.md:19588`)
> - **Dropped tracked-service leg.** I would retain a service-only regression and correct PLAN’s rationale. A successful system sample without Compose can leave the loop immediately. The final package look reads dpkg, and the final Compose look filters to Compose entries. Neither guarantees another read of an ordinary tracked user service. Its state can therefore be the last account answer that matters. The common transport’s return check covers it today, and a returned error correctly makes service evidence unavailable. The dropped leg would independently protect that wiring. (`docs/PLAN.md:19609`, `crates/ud-exec/src/run.rs:7217`, `crates/ud-exec/src/run.rs:7392`, `crates/ud-exec/src/run.rs:7691`)
> - **Restore and the four expectation changes.** Accept retaining *failed, restored* when verification completed before cleanup lost the binding. Accept discarding late answers. The four changes are justified: first-origin loss ends *not started*, loss during the backup answer ends *backup failed*, the first unacknowledged discard leaves both entries recorded, and A40 permits the earlier refusal wording while still asserting the missing listener evidence, machine loss and zero later calls. One owner-facing correction follows: when the first discard may already have executed, say **“Cleanup was not confirmed”**. The existing note asserts the set-aside data is still present, which the desk cannot establish. (`crates/ud-exec/src/run.rs:5460`, `crates/ud-exec/src/run.rs:5487`, `crates/ud-exec/tests/run_user.rs:4730`, `crates/ud-exec/tests/run_user.rs:4821`, `crates/ud-exec/tests/run.rs:8243`)
> - **Pi and UI copy.** Accept §15.2.9 and the matching trials description. They specify the fixed, unprivileged identity, user-manager and linger reads performed by the desk outside an incident grant. Both shortened refusal sentences explain the disabled action where the owner encounters it. Each earns its place under the UI copy rule. (`docs/DESIGN.md:18772`, `docs/trials/vm-stage1-acceptance.md:164`, `crates/ud-core/src/update_row.rs:240`, `crates/ud-core/src/update_row.rs:902`)
>
> **VM evidence.** Credit the reported twenty sessions, distinct desk and target, A17 on the desk, and one staged set with all four binaries freshly built from `a388e97`’s code. The subsequent changes through HEAD are documentation only. The record satisfies all four P354 qualifications. A2 distinguishes the step-5 save refusal from the POST’s unavailable-record response. A12 marks the drain, overlap, discarded publication and retry as inherited. A20 credits `!` through apt’s refresh refusal. A40 claims process **end order** only and discloses that neither audit rule logged an event. The fresh helper supersedes the earlier reuse qualification. I found no private installation identifier in the trials record. (`docs/trials/vm-stage1-acceptance.md:9`, `docs/trials/vm-stage1-acceptance.md:71`, `docs/trials/vm-stage1-acceptance.md:81`, `docs/trials/vm-stage1-acceptance.md:89`, `docs/trials/vm-stage1-acceptance.md:151`, `docs/trials/vm-stage1-acceptance.md:174`)
>
> **Milestone gates**
>
> | Milestone | What remains |
> |---|---|
> | **Stage 1 VM acceptance** | Return findings 1–3 to the issue resolver, settle the production SSH send boundary and restart deadline, then apply the coordinator’s one-corrected-build rule. Preserve the VM functional credit, expressly inherited A12 evidence, and intermediate Batch 6 acceptance. (`docs/reviews/astra-p354.md:86`) |
> | **First real-server account update / first rollout** | Complete VM acceptance, close **C** on the lost wrapper-refusal diagnostic, report to the owner, and obtain the owner’s explicit go-ahead. Protected-name ordering and routine Pi wording are settled. Before upgrading an installation with a legacy Pi-per-user record, demonstrate supported recovery, withdrawal of old wrapper trust for other hosts, and re-enrolment without editing the database. A fresh installation avoids that conditional gate. (`docs/reviews/astra-p354.md:87`, `docs/PLAN.md:19655`) |
> | **First real-server system-package update** | Complete rollout and A40 admission, close **B** on excluded-package loss in the recovery record, and resolve remaining clock/timing cases. Both **D** paths still precede Stage 2 incident logins: failed-restart journal selection and delayed incident save after transport loss. Compose **2.35.0** minimum-version presentation and the forward-clock container case still precede first real-server container enrolment. C1 exercised **2.35.1**. (`docs/reviews/astra-p354.md:88`, `docs/trials/vm-stage1-acceptance.md:58`) |
> | **First release** | Finish legacy trust/remedy presentation and the tested Pi-per-user recovery. Decision 57’s legacy-execution ignores remain conditional on retiring that executor and retaining active coverage of reachable refusals and shared behavior. The signed container-item pre-start read still gates the release enabling container-item Update. The re-signed A10 and A21 renewal evidence, earlier scoped Batch 5/6 closures, daily-health and approved-account prompt, setter retirement, migration 0060 and discovery-copy closures stand. (`docs/reviews/astra-p354.md:89`, `docs/reviews/astra-p351.md:47`) |
>
> I reviewed `9d2702f..a69fbdd` read-only. The clean fmt, clippy and release checks, 2,903 passes, 137 ignored, four skipped, disabled-fix runs, staged hashes, VM observations, rollback and shutdown are implementer-reported. The initial `ud-root` timing failure reportedly passed three isolated reruns and the full rerun. I did not compile Rust, execute the harness, edit the checkbox, or access either VM or a server. (`docs/PLAN.md:19621`)

## Part 2 — Coordinator's rulings

- **The checkbox:** *VM acceptance* is unticked, with the hold recorded
  under it.
- **P353 findings 1 to 3:** partial after fix attempt 2, so they go to the
  issue resolver for an independent critical or non-critical judgment
  (`resolver-p353-1-3.md`).
- **The restart deadline:** raised at P354 and partial after fix attempt 1,
  so it goes to fix attempt 2, not the resolver.
