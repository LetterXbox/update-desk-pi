# Resolver record: P353 findings 1 to 3 after two fix attempts

- **Escalated:** 2026-11-25, under the owner's rule of 2026-11-21. The coding
  model gets two fix attempts on an Astra finding. If Astra still doesn't
  pass it, Claude Fable 5.2 and Gemini 4 Carbon each judge independently
  whether it is critical.
- **Issue:** account sends held to the run's accepted machine and key, P353
  findings 1 (pre-start), 2 (A40 tracked-account reads) and 3
  (account-operation admission). P355 names one shared defect.
- **Decision:** both judges rate both escalated sub-paths **not critical**.
  GPT-6.2 Astra confirmed this in P356.
- **Outcome:** deferred, with Astra confirming. Both sub-paths may stay
  open past Stage 1 VM acceptance and past the first real-server account
  update. The coordinator carries them to the first release as a gate.
- **Not escalated:** P354's restart deadline is on its first failed
  attempt and goes to fix attempt 2.

## Lineage

| Raised | Fix attempt 1 | Reviewed | Fix attempt 2 | Reviewed |
|---|---|---|---|---|
| P353, findings 1 to 3 | `19efb9d..97b8f36` (*P353 fix attempt 1* and follow-up) | P354: partial, all three | `0d97017`, `a7275ff`, `a771686`, `71c2b20`, `e40b9be` (*P354 fix attempt 2*) | P355: partial, all three |

The escalated paths are those P355 names, at HEAD `f7e1961`:
- **(a) Below the gate, inside one admitted request:** `HeldTransport`
  admits a request once and then awaits the SSH transport, which can wait
  on the master lock, open a master, and after an attach failure that sent
  nothing, submit the command on a direct login, with no binding check
  before that submission.
- **(b) Lost and restored inside one await:** a failed re-check followed by
  a successful one restoring the same digest within one request passes the
  return check, and pre-start can then end *already up to date*.

## The bar

An issue is critical if, in a realistic case, it can lead to any of these:
- a wrong or unrecoverable change on a managed host;
- a lost or unusable backup, or a restore that runs over the wrong state;
- an action the owner did not authorise, or a bypass of an approval gate;
- a breach of the `AGENTS.md` safety or privacy contract, or of a security or
  credential rule.

## Verdict — Claude Fable 5.2 (high)

> **(a) Below the gate, inside one admitted request**
>
> - `VERDICT:` not critical. Criticality does not differ between a read and a mutating transfer; the classes are broken out in the fields below.
> - `BAR CLAUSE:` none.
> - `FAILURE SCENARIO:` An item's run has accepted machine M and the account key. `HeldTransport::run` (or `run_stream`) admits a request, then awaits `SshTransport`. During that await an owner-session action publishes a loss (traced below). The command is then submitted on a fresh login to whatever presents the pinned host key and accepts the account key. That happens either after `ensure_master`/`open_master` (up to 15 s) or, for non-stream `run`/`run_with_input` only, on `ssh_run`'s direct login after an attach failure. `run_stream` has no replay. What follows, by class:
>   - **Reads** (`id -un`, the installed read, tracked unit/`ss`/cgroup reads, follower polls, output fetch): no host change. The return check discards the answer, the loss becomes sticky, and the item ends *not started*, evidence unavailable, or *uncertain*.
>   - **Streamed ud-xfer mutations** (Stage, Rename, Discard):
>     - Rename: the rename is journalled on the desk before it is sent, the answer is discarded, and `reconcile_pending` is refused, so it ends "could not be settled; its journal stays for the owner".
>     - Discard: the sibling stays recorded and the note says it is still on the host. A later discard of an absent sibling answers done.
>     - Stage: copies stay recorded by name for the owner.
>   - **Non-stream launch and stop:** the unit may start on the host. The launch answer is discarded, the next poll is refused, and the command is recorded *uncertain* through `command_uncertain`. The run ends *uncertain* with its lock quarantined.
> - `REASONING FOR ASTRA:`
>   1. **Same host effect as a case already accepted.** A loss published just after submission, instead of just before, gives the identical host effect and record. P354 and P355 accept that case ("discarding late answers", "*uncertain* is conservative even at launch"). No path here yields *updated*, *already up to date* or *restored*, or reads as *not started* after a launch that may have run. The backup stays on the desk (`kept_on_desk`), and `back_up` sends no Stage, Rename or Discard.
>   2. **What loses a binding mid-run.** The routes I traced are owner-session only: `recheck_host` (the capability route and the discovery roots save) and enrolment's `share_host_key`. The assistant's `ud_recheck_request` is a record re-check. While a run has not ended, `record_machine` refuses a different digest (`unresolved_in`), and `clear_host_state` and the catalog removal refuse too. So a mid-run loss means a re-check failed to publish, which says nothing about the machine having changed. The late command is then the owner's clicked action on the accepted machine.
>   3. **A different machine needs stacked conditions.** It must present the pinned host key (`pinned_to`), accept the account key, and replace M after acceptance, with the owner's re-check landing inside that one request's SSH setup. Even then the helper refuses Rename and Discard by inode (`RestoreUnverified`, `DestinationChanged`, sibling ident in `remove_tree`). Without the re-check, the same request reaches the same machine with the binding still reading current, so closing (a) would not remove that exposure.
>   4. **Not a contract breach.** I read `AGENTS.md` and `docs/REQUIREMENTS.md`. The click is still the authorisation; no model, root path or approval gate is involved.
> - `RESIDUAL RISK:`
>   - **Launch has no on-host identity check.** Under the conditions in point 3, a launch could run the approved package update as the same-named account on the other machine, recorded *uncertain*.
>   - **Stage** could build its copy beside the path on that machine.
>   - **The module text overstates.** `crates/ud-exec/src/held.rs` says the binding is read "immediately before it is sent", which is not true below the gate.
>   - **Wording.** The *uncertain* reason says "nothing more was sent", and the discard note asserts the set-aside data is still present (P355's "Cleanup was not confirmed").
>   - **No test evidence.** The fake transport cannot show delayed master setup or the direct replay.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes, for every class, past the first real-server account update (and so past Stage 1 VM acceptance).
>
> **(b) Lost and restored inside one await**
>
> - `VERDICT:` not critical.
> - `BAR CLAUSE:` none.
> - `FAILURE SCENARIO:` While one per-user request is awaited, a failed owner re-check clears currentness (`machine_not_current`). A second, successful re-check then publishes the same digest (`record_probed_machine`). `HeldTransport::returned` compares only the current pair, so the answer passes and the sticky loss is never set. Two forms:
>   1. Pre-start's installed read passes, and the account-evidence branch of `take_item` ends *already up to date*.
>   2. Combined with (a), a request admitted before the loss is submitted during it and returns after the restore. The run continues and can reach *updated* or *restored*.
> - `REASONING FOR ASTRA:`
>   - **The restoring event is positive evidence.** It is a fresh machine-id read through the control login over the pinned host key that equals the digest the run accepted. The failed re-check established no other machine, since a different digest cannot be recorded mid-run.
>   - **A wrong-machine answer needs M replaced and put back inside one await.** I do not consider that realistic.
>   - **Form 1 changes nothing on the host.** Its result is a true reading of the accepted machine.
>   - **Form 2 still passes the run's own checks.** That means verification, and the root read against the desk's copy where the wrapper works (`confirm_as_root`).
>   - **It needs two re-check publications inside one request.** They must come in fail-then-succeed order, and each probe command has a 20 s timeout.
>   - This is a gap in evidence of uninterrupted binding for behaviour that is already safe, as P355's own text puts it.
> - `RESIDUAL RISK:` The record cannot show that the binding was continuous through an in-flight read. A successful terminal result can formally rest on an answer received across a cleared-and-restored interval. A loss counter or generation compared at admission and return would close it.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes, past the first real-server account update (and so past Stage 1 VM acceptance).

## Verdict — Gemini 4 Carbon (high)

> ### Sub-path (a) — Below the gate, inside one admitted request
>
> *(Reads and mutating transfers do **not** differ in criticality: both are **not critical**, though their host side effects differ and both are analysed below.)*
>
> - `VERDICT:` not critical
> - `BAR CLAUSE:` none
> - `FAILURE SCENARIO:`
>   - **Inputs and state:** An item holds its host's exclusive lock (`crates/ud-exec/src/prestart.rs:190`) and runs over `PinnedSsh` with multiplexing enabled (`crates/ud-web/src/pi_runs.rs:828`), pinned to a private `known_hosts` containing only the click snapshot's `item.host_key` (`crates/ud-adapters/src/transport/ssh.rs:16-34, 171-174`). A per-user request passes `HeldTransport::admit` (`crates/ud-exec/src/held.rs:213, 227, 243`), `prestart`'s check (`crates/ud-exec/src/prestart.rs:281`, `crates/ud-exec/src/run.rs:8995`), or `Recovery::run` (`crates/ud-exec/src/commands/bound.rs:350`) while `account_binding_now` (`crates/ud-store/src/read_helpers.rs:300`) is current. Update Desk has no automatic or scheduled background capability probe, and `unresolved_in` (`crates/ud-store/src/host_lock.rs:265, 418`) blocks recording a different host key or machine digest while the lock is held; the binding can become non-current mid-call only if the owner concurrently runs `recheck_host` (`POST /api/hosts/{id}/capability` or `PUT /api/discovery/hosts/{id}`, `crates/ud-web/src/routes/monitoring.rs:1165, 1267`, `crates/ud-web/src/routes/discovery.rs:130`), clearing `host_machine_current.current` on probe failure/mismatch or updating `enrolled_key`. Meanwhile, inside `SshTransport`:
>     1. For **both** `ssh_run` and `run_stream` (`ssh.rs:840, 901`), `ssh_command` (`ssh.rs:960-989`) calls `ensure_master` (`ssh.rs:690-752`), which reaps a dead master (up to 2 s) and spawns `open_master` (`ConnectTimeout=8`, socket wait up to 15 s). If `open_master` fails or times out after the concurrent `recheck_host` cleared `current`, `ssh_command` notes the fallback and spawns a direct non-multiplexed `ssh` process (`ssh.rs:988`) with no binding re-check.
>     2. For `ssh_run` (`ssh.rs:909-923`, non-streaming calls), if a multiplexed client fails to attach and prints `ud-mux-not-attached-<token>` (having sent nothing), `ssh_run` opens `direct_command` and submits `argv` with no binding re-check.
>   - **What happens on the host and in the desk's record:**
>     - **Reads and follower polls (`id -un`, `installed`, A40 tracked unit/listener reads, npm origin/manifest/candidate reads, verification reads, follower polls):** Nothing changes on the host. When the call returns, `HeldTransport::returned` (`held.rs:172`), `prestart`'s return check (`run.rs:9020`), `account_version` (`run.rs:3411`), or `listens_as` (`run.rs:4885`) sees the non-current binding, latches `tx.lost`, discards the answer, and ends the item in a safe non-success state (`not_started`, `backup_failed`, `uncertain`, or `failed, not restored`). Calls without their own return check (`prestart` `id -un`, follower `POLL_UNIT`/`READ_OUTPUT`) are immediately followed by a gated read before any terminal success can occur.
>     - **Mutating transfers (`ud-xfer` `stage`, `rename`, `discard`):**
>       - *On the same machine (concurrent failed `recheck_host`):* If `rename` (`crates/ud-exec/src/account_copy.rs:1259-1351`) runs after the fallback, `rec.pending` was already journaled locally; `ud-xfer` (`crates/ud-xfer/src/host.rs:2198-2246`) verifies exact `(dev_major, dev_minor, ino)` and file SHA-256 digests and restores that one path from the host's own backup; `HeldTransport::returned` then rejects `Ok(StreamExit)` and latches `tx.lost`, blocking `reconcile_pending` and leaving `rec.pending` journaled, any remaining paths untouched, the desk's backup intact, and the run ended `failed, not restored` with the host lock **quarantined** (`crates/ud-exec/src/run.rs:5384, 8826`). When capabilities are current again and the owner runs recovery Restore, `reconcile_pending` (`account_copy.rs:937, 1108`) settles the journaled path (`Plan::Skip`) and finishes restoring the rest. If `discard` (`account_copy.rs:1408-1430`, reached at `run.rs:5488` only after Restore is already root- and health-verified) runs, `ud-xfer` (`crates/ud-xfer/src/host.rs:2284-2317`) deletes only `.ud-xfer-<name>-<run_id>` matched by exact inode; `HeldTransport::returned` rejects `Ok`, leaving the sibling listed in `rec.siblings` and concluding `failed, restored` with an inaccurate note that set-aside data remains on the host.
>       - *On a different machine at the same address:* Any host with a different SSH host key is rejected by OpenSSH (`PinnedSsh`). Even on a replacement machine sharing the enrolled SSH host private key and account SSH key—and with a manual `recheck_host` completing in the same 8–15 s `open_master` failure window (without which SQLite still holds `current = 1`)—`ud-xfer` refuses `rename` (`RestoreUnverified` / `DestinationChanged`) before `renameat2` and no-ops `discard` because `.ud-xfer-<name>-<run_id>` with matching `(dev_major, dev_minor, ino)` does not exist there.
> - `REASONING FOR ASTRA:`
>   - **Reads:** Zero host mutation occurs, and return-side gating discards the late answer and forces a safe stop; no terminal success can rest on it.
>   - **Mutating transfers (and other per-user calls):** First, because no background job modifies `host_machine_current` or `host_enrolments` and `PinnedSsh` sequentially runs one call at a time (`mux_start` is uncontended), hitting the gap requires a human-triggered `recheck_host` to finish inside the exact window where `open_master` fails (8–15 s) or a local mux socket dies mid-attach, followed immediately by a working direct SSH connection. Second, on the intended host, a late `rename` restores only verified pre-update backup bytes under a durable `rec.pending` journal and quarantines the host lock (`failed, not restored`) with an intact backup that owner Restore cleanly reconciles—a safe, recoverable stop—while a late `discard` deletes only an already-replaced `.ud-xfer-<name>-<run_id>` sibling after Restore was confirmed, leaving only conservative/imprecise cleanup wording. Third, against a wrong host, `PinnedSsh` enforces `StrictHostKeyChecking=yes` on the click's single host key, and even under a same-host-key replacement, `ud-xfer`'s `(dev_major, dev_minor, ino)` and SHA-256 checks prevent `rename` or `discard` from overwriting or deleting foreign state. None of the four critical bar clauses is met in a realistic case.
> - `RESIDUAL RISK:`
>   - Under a concurrent manual `recheck_host` during a transient network glitch, one read command may still execute on the host before its output is discarded, one Restore `rename` may execute on the intended host and quarantine the item as `failed, not restored` with an unsettled `rec.pending` journal requiring owner Restore to finish remaining paths, or one post-Restore `discard` may remove its `.ud-xfer-<name>-<run_id>` sibling while reporting that set-aside data remains (already noted in P355 as `"Cleanup was not confirmed"`). On a hypothetical same-host-key failover machine hit in the same window alongside a manual `recheck_host`, `stage` could leave `.ud-xfer-<name>-<run_id>` staging files or `Recovery::run` could launch a transient unit if the parent/account environment also matched, before the next step/poll halts and quarantines the run.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes — it can wait past **Stage 1 VM acceptance** (and is not a critical blocker for **the first real-server account update** either, though closing it before **the first real-server account update** alongside the `SshTransport` restart-deadline fix is clean since both sit in `crates/ud-adapters/src/transport/ssh.rs`).
>
> ---
>
> ### Sub-path (b) — Lost and restored inside one await
>
> - `VERDICT:` not critical
> - `BAR CLAUSE:` none
> - `FAILURE SCENARIO:`
>   - **Inputs and state:** An account item (in particular on `prestart`'s account-evidence branch, `crates/ud-exec/src/prestart.rs:379`, where no root confirmation runs; or during a `HeldTransport` read in `crates/ud-exec/src/held.rs:172`) passes admission with `(machine = M_A, login_key_id = K_A)` and awaits a single SSH call (bounded by `call_timeout` = 60 s, `crates/ud-exec/src/dispatch.rs:122`). Because `HeldTransport::lost` (`held.rs:51, 103`) records only a loss observed when `refusal()` runs and `host_machine_current` stores a boolean `current` rather than a monotonic loss counter (`crates/ud-store/src/host_lock.rs:453, 1018`), two sequential manual `recheck_host` calls completing inside that single ≤60 s `await`—the first failing (or reading another machine, rejected by `unresolved_in`) to set `current = 0` (`crates/ud-web/src/routes/monitoring.rs:1267`), and the second completing all capability probes to restore `current = 1` with the **same** `(M_A, K_A)` (`monitoring.rs:1249`, `host_lock.rs:438`)—leave `account_binding_now` matching `(M_A, K_A)` when the SSH call returns.
>   - **What happens on the host and in the desk's record:**
>     - In the realistic case (the host stayed Machine A throughout, and `recheck_host` #1 hit a transient error before `recheck_host` #2 succeeded on Machine A), the in-flight SSH call talked to Machine A under `(M_A, K_A)` the whole time; nothing goes wrong on the host or in the record.
>     - For the answer to originate from another machine and pass the return check requires an ABA double swap within one ≤60 s SSH call: Machine A passes `check_machine` -> `alice`'s SSH master to A dies -> the IP moves to a Machine B sharing Machine A's private SSH host key and `K_A` -> the fallback SSH read hits Machine B and reports `version >= target` -> owner runs `recheck_host` #1 (`current = 0`) -> the IP moves **back** to Machine A -> owner runs `recheck_host` #2 to completion on Machine A (`current = 1`, `M_A`) -> all before the single SSH read from Machine B exits. On `prestart.rs:379`, the desk records `already_up_to_date` (labelled with account evidence) without running an update, leaving Machine A untouched at its prior version until the next version check.
> - `REASONING FOR ASTRA:`
>   - In every realistic occurrence of `1 -> 0 -> 1` back to the same `(M_A, K_A)` within a single SSH `await`, the machine never changed—a manual probe transiently failed and a second manual probe re-verified the same machine—so the behaviour is already safe and this is purely a gap in proving uninterrupted currentness across an in-flight read (explicitly outside the critical bar). Reaching a wrong result requires a contrived `Machine A -> same-host-key Machine B -> Machine A` double swap plus two manual owner capability re-checks completing inside one 60 s call timeout; even then, `prestart`'s `already_up_to_date` makes no host change and touches no backup, while `Desk::run` on standard wrapper-equipped hosts also requires independent sealed root reads (`confirm_as_root`, `user_root_version`).
> - `RESIDUAL RISK:`
>   - `host_machine_current` tracks point-in-time boolean currentness rather than a monotonic generation/epoch, so an in-flight per-user read does not detect a `current = 1 -> 0 -> 1` bounce back to the same `(machine_id_sha256, login_key_id)` if two manual capability re-checks both complete while that single SSH command is awaiting exit.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes — it can wait past **Stage 1 VM acceptance** (and past **the first real-server account update**).

## Decision

Neither judge rates either sub-path critical, so both go to GPT-6.2 Astra
for confirmation and a ruling on whether each may stay open past Stage 1 VM
acceptance and past the first real-server account update. Astra is asked to
verify, not accept, the two claims both verdicts rest on: that a binding is
lost mid-run only through an owner-triggered re-check, and that a launch or
Stage on a replacement machine sharing the host key and account key is not
a realistic critical case.

## Astra's confirmation — GPT-6.2 Astra (high), round P356

> **P356 verdict at `06fac20` — I confirm *not critical* for both (a) and (b).** Both defects remain open and may pass both named gates. This ruling covers P353 findings 1–3 only. The restart deadline remains a separate Stage 1 VM acceptance item, and the first real-server account update still requires the owner’s go-ahead. (`docs/reviews/astra-p355.md:67`)
>
> | Sub-path | Criticality | May stay open past Stage 1 VM acceptance? | May stay open past first real-server account update? |
> |---|---|---|---|
> | **(a) Submission below the gate** | **Not critical.** One admitted command can start after loss. On the accepted machine, the launch or restore step still belongs to the clicked operation. Rejecting its reply cannot undo it. | Yes | Yes |
> | **(b) Loss and restoration within one await** | **Not critical.** A successful re-probe of the accepted machine can hide the intervening loss. An installed-version read can then end the item *already up to date*. With the same machine and account throughout, that result can be correct despite the gap in evidence. | Yes | Yes |
>
> **(i) What can change the binding.** I found no scheduled or automatic production caller that invalidates a running account’s binding. The owner can re-check explicitly, save changed discovery roots, or confirm enrolment. The last case is broader than sibling key sharing: confirmation on the target itself can publish a probe with no readable machine ID, which clears currentness. A failed re-check also clears currentness if a newer machine publication has not superseded it. The account binding reads the current machine digest and the enrolled account key in one transaction. (`crates/ud-web/src/routes/monitoring.rs:1275`, `crates/ud-web/src/routes/discovery.rs:129`, `crates/ud-web/src/routes/monitoring.rs:894`, `crates/ud-store/src/host_lock.rs:437`, `crates/ud-web/src/routes/monitoring.rs:1267`, `crates/ud-store/src/read_helpers.rs:300`)
>
> For an **already-held lock**, recording a different established machine digest or SSH host key is refused. Enrolment also checks enrolled siblings for unresolved work before sharing a destination key. That sibling safeguard is in the caller, outside the `share_host_key` transaction, so I would limit the claim to the already-held-lock case reviewed here. For (b), a successful re-probe reads `/etc/machine-id` through the pinned control login. The return check compares present values and has no loss counter. The pre-start branch can therefore accept the answer after restoration. (`crates/ud-store/src/host_lock.rs:265`, `crates/ud-store/src/host_lock.rs:417`, `crates/ud-web/src/routes/monitoring.rs:883`, `crates/ud-adapters/src/capability.rs:516`, `crates/ud-exec/src/held.rs:172`, `crates/ud-exec/src/prestart.rs:379`)
>
> **(ii) What the remote operation protects.** Rename checks destination and sibling inode identities. For `Exchange` and `Put`, it also hashes the staged copy and compares it with the recorded entries. `Remove` has no staged copy to hash. Discard checks the run-named sibling’s expected inode and mount, with no content-digest check. These checks protect specific filesystem objects. A clone can preserve inode numbers. The desk journals the pending rename before submission, so losing the reply leaves a reconciliation record. (`crates/ud-xfer/src/host.rs:2198`, `crates/ud-xfer/src/host.rs:2232`, `crates/ud-xfer/src/host.rs:2307`, `crates/ud-xfer/src/host.rs:1327`, `crates/ud-exec/src/account_copy.rs:1259`)
>
> **Launch and Stage have no on-host machine-ID check.** On a replacement, Launch could start the approved command on the wrong host, and Stage could write backup bytes beside the destination there. Either effect would cross the owner’s host boundary. My *not critical* judgment rests on reachability: the replacement must answer a fresh SSH connection with the pinned host key, accept the enrolled account’s login, and receive the request after an owner-triggered invalidation lands between admission and submission. A failed re-check on an otherwise unchanged host is realistic. I do not rate the additional same-credential replacement in that interval as realistic for these gates. This judgment does not depend on master setup failing or taking a particular number of seconds. Even successful setup leaves a submission gap, and streams can take that gap despite having no attach replay. (`crates/ud-web/src/pi_runs.rs:828`, `crates/ud-adapters/src/transport/ssh.rs:960`, `crates/ud-adapters/src/transport/ssh.rs:917`, `crates/ud-adapters/src/transport/ssh.rs:840`, `crates/ud-exec/src/commands.rs:145`, `crates/ud-xfer/src/host.rs:2101`)

**Result:** confirmed. Both sub-paths are carried into PLAN Task 33, under
*P354 fix attempt 2*, as deferred past VM acceptance and the first
real-server account update, closing before the first release. The restart
deadline stays a Stage 1 VM acceptance item, on fix attempt 2.
