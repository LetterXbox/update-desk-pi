# GPT-6.2 Astra review P366: the VM evidence on `f9c09ad`'s build confirmed; the representative test machines may begin

- **Review:** GPT-6.2 Astra, round P366 (2026-12-01), in its own checkout of
  HEAD `e8e8bb0`. A confirmation round over the whole VM acceptance on
  `f9c09ad`'s build: the record against the session logs, the tick, the P363
  and P364 items whose VM evidence was outstanding, and the gates. The code
  was written by Opus 5.5. Checkout, logs, queue outputs and notes read only.
- **Verdict:** the credited outcomes, the tick and the outstanding VM evidence
  are confirmed. One non-critical wording correction: the stuck-host session
  records no staged `ud-xfer` hash. The build meets the gate to begin the
  representative test machines.

## Part 1 — Review text (P366)

> 1. **Acceptance record — confirm the credited outcomes.** Correct the binary-identity sentence in both the trial record and PLAN. The stuck-host session establishes a narrower claim. No rerun is needed.
> 2. **VM acceptance — keep it ticked on `f9c09ad`.** The 39 completed sessions support the tick with the recorded qualifications. Only documentation changed between that build and the reviewed HEAD, `e8e8bb0`.
> 3. **P363 and P364 — close the outstanding VM evidence** for Restore, restart judgment and the ordinary template-unit cases. The test-only paths and the two P364 first-release findings retain their existing dispositions.
> 4. **Representative test machines — the product build meets the gate to begin the test-machine trials.** Execution remains subject to the owner’s go-ahead and the existing attended-harness conditions at `b92ca65d`. Representative-machine acceptance itself still requires results from those machines.
>
> ### 1. Record and build identity
>
> I counted 39 distinct completed session logs and 39 successful session exits across the eight queues. The stopped queue recorded completion of the installer-image template session. The operator’s contemporaneous note places the interruption in the next session’s initial rollback. The cloud-image service cases then ran in full in their own queue. **“No acceptance case or leg was rerun”** is accurate. It also distinguishes the interrupted setup, the earlier preflights and A2’s in-script PyPI retries.
>
> The full SHA-256 values printed in 38 sessions match all four values in the trial record. In `S`, lines 59 and 68 both identify the earlier `ud-xfer` (`6acceb8a…`). After the desk changes builds, the log identifies the staged `update-desk`, reports the wrapper becoming current and prints its matching digest prefix `bc8d7a9d`. The read-helper digest matches and its bytes are identical across the builds. There is no later `ud-xfer` digest in `S`.
>
> I would use this wording in both records:
>
> > Thirty-eight sessions recorded all four staged binary hashes. The stuck-host session began on the earlier build. After the switch it identified the new desk and current wrapper and reported the matching read-helper digest. Its only recorded `ud-xfer` hash is the earlier build’s.
>
> `S` earns credit for recovering the earlier apt failure. The recorded sequence includes the held state, refused Restore, the owner’s Accept, the still-unavailable update, manual completion of dpkg’s pending work, and a subsequent verified update. None of that credit depends on an account transfer. The separate account session identifies the staged `ud-xfer` and exercises it.
>
> ### 2. Basis for the tick
>
> The outcomes I spot-checked support the reasons given for credit:
>
> - **A12.** The first health result appeared about 6.24 seconds after admission. The update claimed the lock about 0.10 seconds later. The other results followed the run. The 60-second drain, discard and retry retain their explicitly inherited Batch 2 credit.
> - **A40 and account separation.** The healthy service passed. With another account listening on the expected port, HTTP still succeeded, the listener check failed, and the host was held. Process accounting supports end order only. The account session counted zero control or per-user logins during withdrawal. A13’s account-command restart and follower deadlines remain test evidence.
> - **Package loss and recovery.** B, chunked B and closing inventory retained the excluded package’s removal in the failure record. The closing-inventory leg confirmed absence as root before the verdict. After the package was put back by hand, Restore still named the loss outside its coverage.
> - **Real packages.** The wrong-architecture cache leg refused when no native archive could be kept, then restored from the rebuilt native archive. The failing trigger recipient prevented Restore until dpkg was settled. On the realistic 25-package set, Restore recovered the recorded package, service and container state. The clean run made the four judged restarts. C1 earns its recorded Compose 2.35.1 coverage.
>
> ### 3. Outstanding VM evidence
>
> | Item | P366 ruling |
> |---|---|
> | Kept architecture at Restore | **Closed on the VM.** L1 confirmed the manually restored amd64 build and started its unit. In L2, the same version with architecture `all` met `host_changed` at the guarded stop. The service invocation and recorded backup stayed the same. L3 carried the architecture from one backup into the successful upgrade. L4 refused an intervening architecture substitution before the package step and held the host. L5 removed the recorded architecture, suppressed Restore, returned HTTP 422 on a direct request and recorded zero host requests for it. The page’s manual procedure put the known package back. The inner wrapper refusal, `restore_unverified` and dispatch encountering a legacy set retain test-only credit. |
> | Restart judgment | **Closed for the trusted-wrapper VM paths.** Both the item and system row refused the missing required unit before change. Removing the drop-in allowed the retry and restart. The transient leg logged a stale view and returned `allowed` across systemd re-executions. A malformed or mismatched typed judgment remains covered by tests. |
> | Template units and ordinary services | **Closed for the requested VM cases.** `V` and `Vd` each show 14 services updated, restarted and active, with eight rows lacking an Update control. `Vt` and `Vtd` reproduce the five template-package outcomes separately. All five cards were accepted. OpenSSH and chrony updated and restarted on both images. Valkey and MariaDB reached `unit_link_unsupported` in the wrapper plan. Postfix had ambiguous origin. Those three receive no restart credit. CUPS separately failed the card’s unit-ownership check and also had a refused wrapper plan. No judged restart was refused in the ordinary-services sessions. |
>
> The 128-instance batch boundary and 512-unit limit retain test coverage. P364’s unusable identity and identity-only full-property reply remain due before first release under the resolver ruling. The co-installed-instance comparison retains its P364 closure.
>
> ### 4. Milestones
>
> | Milestone | Gate after P366 |
> |---|---|
> | Representative test machines | **Ready to begin on `f9c09ad` with owner authorization.** Preserve all `b92ca65d` harness conditions, including attended operation, fresh desk identity and verification, and the one-at-a-time then combined sequence. This evidence gives no reason to change those conditions. Earn acceptance on the test machines with their actual selections, origins, exclusions, required services and Restore. |
> | First real-server account update or rollout | C remains closed. Report the applicable evidence and obtain explicit owner approval. A legacy Pi-per-user installation still needs supported recovery, withdrawal of old wrapper trust on other hosts and re-enrolment without database editing. |
> | First real-server system-package update | **Blocked pending representative-machine acceptance.** Preserve corrected A40, follower waits, B and closing-inventory coverage. Report the tested build, actual package selection, usable origins, service coverage and Restore result, then obtain explicit owner approval. |
> | First Stage 2 incident login | Resolve both D paths covering failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle the Compose 2.35.0 minimum-version presentation and forward-clock case. Retain the backward-clock last-look test gap. |
> | First public push | Mask the remaining stock-fixture serial and settle the affected history before pushing. |
> | First release | Close both deferred P364 template-evidence findings. Carry forward P353(a/b), restart and follower timing, reads across withdrawal, legacy trust and recovery presentation, Decision 57 executor retirement with reachable coverage, and the signed container pre-start read for the release enabling Update. Retain the P360/P361 reader and Copy deferrals, linked-keyring and ambiguous-origin support where needed, MariaDB and Valkey limits, refusal wording and the release checklist. Both P358 Copy findings remain closed. |
>
> **New observations.** The binary-identity wording correction is non-critical. I found no additional issue in this confirmation scope that meets the critical bar. This ruling is based on read-only inspection of the checkout, session logs, queue outputs and operator notes.

## Part 2 — Coordinator's rulings

- **Wording:** Astra's sentence replaces the binary-identity claim in the
  trials record and in PLAN. No rerun.
- **VM acceptance** stays ticked on `f9c09ad`'s build.
- **Gates:** as Astra's milestone table. The representative test machines begin
  under the harness conditions already recorded and the owner's earlier
  go-ahead for them; no real server is authorized.
