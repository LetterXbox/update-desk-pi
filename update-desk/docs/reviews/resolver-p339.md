# Issue resolver: P339 (A critical, partial after its final fix, to the owner; B, C and D not critical, confirmed and deferred)

- **What was escalated:** four Batch 4 findings that were still partial
  after two fix attempts (P338, then P339). The record is
  `astra-p339.md`, "Remaining failure paths".
  - **Issue A, P337-4, health checks during a system run:** path 1 (another
    listener satisfies a tracked container's HTTP check) and path 2 (a
    restarting container passes the compose check with no stability
    baseline).
  - **Issue B, P337-5, nothing removed:** path 3 (a named read observes an
    excluded package's removal, and a later sample erases that evidence).
  - **Issue C, P337-7, why a row is unavailable:** path 4 (the daily vector
    reader drops the wrapper's refusal code when the wrapper exits 1).
  - **Issue D, P337-9 with P338-3, the incident record:** path 5 (a failed
    restart's journal can be cut by the eight-unit limit) and path 6 (a
    capture read that loses contact can delay saving the incident through
    the follower's recovery grace).
- **What was judged:** HEAD `9918f1d`, which is the code Astra reviewed in
  P339 plus the DESIGN-only update `0a6758b`.
- **The judges:** Claude Fable 5.2 (high effort) and Gemini 4 Carbon (high
  thought level). Each worked read-only in its own checkout from the same
  brief, without seeing the other's answer.
- **The bar:** critical means, in a realistic case, any of these: a wrong or
  unrecoverable change on a managed host; a lost or unusable backup, or a
  restore over the wrong state; an action the owner did not authorise, or a
  bypassed approval gate; a breach of `AGENTS.md`'s safety or privacy
  contract, or of a security or credential rule.
- **Verdicts:**

  | Issue | Fable | Carbon | Decision |
  |---|---|---|---|
  | A | not critical | **critical** | **Critical:** one more fix |
  | B | not critical | not critical | Not critical: to Astra for confirmation |
  | C | not critical | not critical | Not critical: to Astra for confirmation |
  | D | not critical | not critical | Not critical: to Astra for confirmation |

- **Decision:**
  - **Issue A** is critical, because one judge says so. The coding model
    makes one more fix, using both judges' smallest-fix advice. If the next
    Astra round doesn't pass it, the owner decides, with all three views.
  - **Issues B, C and D:** both judges' reasoning goes to Astra in the next
    review round (P340), which is due anyway. If Astra confirms, each is
    deferred to PLAN's later list with the gate Astra names.

---

## Fable 5.2's verdicts

> ISSUE: A
> VERDICT: not critical
> BAR CLAUSE: none. The closest is "a wrong or unrecoverable change", and it is not met.
> FAILURE SCENARIO:
> - **Path 2 (the realistic one).** A host has an in-scope, checker-accepted container card whose containers have no Docker health check. The owner clicks the system row. The upgrade breaks the service, so its container starts, runs some seconds, exits and starts again (assumed engine behaviour: a restart policy, or a slow crash). The first sample that sees `running` passes. The run ends *updated*, its backup is kept and the host is not quarantined. One such sample can also confirm the owner's Restore and release quarantine.
> - **Path 1.** The card also has an `http` check. Its container runs but no longer publishes the port, and another listener there answers an expected status. Both checks pass.
>
> REACHABLE AT HEAD: yes.
> - No baseline: `crates/ud-exec/src/verify.rs:324-330`.
> - The first passing sample ends verification: `crates/ud-exec/src/run.rs:6148-6156`.
> - The compose report is judged, then dropped: `run.rs:6335-6347`.
> - The http branch reads only the unit report, with `None => {}` for a container: `run.rs:6348-6368`.
> - Restore takes one sample: `run.rs:6418-6426`.
> - The ordinary container verifier does both: `run.rs:3387`, `:3425`.
>
> REALISTIC: Path 2 yes, on a real host with such a card. Path 1 hardly: it needs the container recreated without its port and a second listener answering correctly.
> REASONING FOR ASTRA:
> - **The change is the authorised one.** S is at its candidates, X is untouched and nothing is removed. Neither path touches the package post-checks.
> - **The backup is not lost.** It is marked kept (`run.rs:2753-2771`) and holds the pre-update state.
> - **No gate is bypassed.** A falsely confirmed Restore still has every kept package confirmed by dpkg (`run.rs:6401-6417`). A click with the system row holds no other item of that host (`crates/ud-core/src/click.rs:265-275`), so nothing of that click resumes. I didn't trace items of other clicks waiting on the lock; each would be owner-clicked.
> - **The contract is kept.** REQUIREMENTS asks for typed checks and an independent recheck (`docs/REQUIREMENTS.md:26`, `:405-410`), and the checks stay deterministic and independent. Stability and the binding re-read are DESIGN 14.13 rules (`docs/DESIGN.md:17473-17477`, `:17486-17492`), so this is a design-conformance gap. 15.2.6 documents the weaker check (`:17949-17952`) while 15.2.7 still points at 14.13 (`:18090`).
> - **The cost.** For the system row, a failed post-check is the only route to Restore:
>   - no Restore is offered after *updated* (`crates/ud-web/src/view_updates.rs:384-402`; `crates/ud-store/src/recovery.rs:405-417`, `:506-515`);
>   - the daily health run skips container cards (`crates/ud-web/src/scheduled.rs:564-569`).
>
>   A false pass is therefore silent and withdraws the desk's rollback. That is the position of any breakage no check covers, including the limits P339 accepts in rulings 1, 2 and 4.
>
> RESIDUAL RISK: A flapping tracked container, or one whose port another listener holds, can be reported *updated* or *restored*. The desk shows nothing. The owner finds it outside the desk and must put packages back by hand.
> CAN IT WAIT PAST THE NEXT GATE: yes, with a named closing point. The acceptance cases have no container case (`docs/DESIGN.md:18848-18873`) and the test VM has no Docker, so the gate neither exercises this nor depends on it. It must close before the first real server with a tracked container card, for example with Batch 5's tracked-check limits.
>
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO:
> - **(a)** In one sample, the whole-set read sees excluded package X on disk. An outside package operation removes X before the named read that follows, which reports X absent. The sample fails, but it is not decisive, so it is sampled again. If X is back at its frozen version (its installed one, not the candidate) within the 10-second poll, the next sample passes. The run ends *updated* and its backup is kept.
> - **(b)** The same sighting on the last admitted sample fails the run, but no `after`/`removed` step is written. The Restore wording then does not list X as not restorable.
>
> REACHABLE AT HEAD: yes.
> - `decisive` comes from the whole-set read only: `crates/ud-exec/src/run.rs:6185-6214`.
> - The named read and its failure: `run.rs:6230-6247`, `:6273-6280`; `crates/ud-core/src/system.rs:316-331`.
> - A non-decisive failure is sampled again: `run.rs:6148-6159`, with the poll at `run.rs:128`.
> - The Restore wording reads only the recorded step: `run.rs:5976-5995`, `:5810-5819`.
>
> REALISTIC: barely. It needs another root package operation during the two-minute verification, landing between two reads of one sample. For (a) it also needs an explicit reinstall of the older version within ten seconds.
> REASONING FOR ASTRA:
> - **(a) ends in the verified state.** X is at its frozen version and settled, S is at its candidates, the audit is clean, and the next whole-set read misses nothing. The desk made no wrong change, and the kept backup is the right one.
> - **The fix closes only a sub-case.** A round trip that falls wholly between two samples is invisible to any fix. DESIGN already accepts the unobserved round trip (`docs/DESIGN.md:18349-18357`). Making package failures terminal catches only the case where a read lands inside the gap.
> - **(b) fails safe.** The failure text names X, the incident is saved and the host is quarantined.
> - **Restore cannot run over a host missing X.** Every guarded request, Restore's included, carries X at its frozen version (`run.rs:4795-4835`). The wrapper's locked comparison would refuse with `host_changed`, which is terminal, so only Accept remains.
>
> RESIDUAL RISK:
> - In (a), the outside round trip is not reported. If it purged X's configuration, the row says nothing; the named read's result stays in the command ledger.
> - In (b), the Restore text omits "cannot bring back X". The failure line and the later `host_changed` both name X, so it is visible.
>
> CAN IT WAIT PAST THE NEXT GATE: yes.
>
> ISSUE: C
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: A Debian host has an installed foreign-architecture package, or more than 64 pending packages. On each daily pass the wrapper writes a sealed refusal and exits 1. The vector reader keeps the refusal, then requires exit 0, so it returns "its unit did not end cleanly". The row reads *no usable vector: the read of the host's pending packages did not finish (its unit did not end cleanly)*. It does not name the multiarch or too-many-pending cause.
> REACHABLE AT HEAD: yes.
> - A refusal exits 1: `crates/ud-root/src/step.rs:2264-2268`, `:2443-2444`; the refusal itself at `step.rs:571-575`.
> - The reader's success test: `crates/ud-adapters/src/checker_root.rs:273-291`.
> - The generic reason: `checker_root.rs:549-565`.
> - The specific arms at `checker_root.rs:579-586` are reached only by a fake that answers exit 0.
>
> REALISTIC: yes. Any host with a foreign architecture enabled hits it on every daily pass.
> REASONING FOR ASTRA:
> - **The safe half holds.** The observation is still stored as unusable (`crates/ud-web/src/scheduled.rs:317-346`).
> - **The row offers nothing.** It shows no form (`crates/ud-web/src/view_updates.rs:411-416`).
> - **The click refuses.** It refuses that vector, or an older one once a newer unusable one exists (`crates/ud-store/src/clicks.rs:1099-1108`).
> - **Only the reason is wrong.** No package operation, backup or approval depends on the text. The bar names missing diagnostics as not critical.
>
> RESIDUAL RISK: The owner sees a generic "did not end cleanly" every day and may look for a transport or unit fault instead of the real cause. It is visible on the row and changes nothing on the host. The fix is small (accept the documented exit 1 when a refusal is present) and needs a fake that answers exit 1.
> CAN IT WAIT PAST THE NEXT GATE: yes. The test VM has no foreign architecture, so the acceptance cases do not meet it.
>
> ISSUE: D
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO:
> - **Path 5.** A click lists nine or more restart units. One restart command fails while the unit stays active and its checks pass. The journal order ranks only records that failed verification first. The unit shares the restart rank, is sorted by name, and can fall past the eight-unit cut. Its journal is left out.
> - **Path 6.** A capture read starts with 15 seconds left and the host stops answering. The command's deadline is clamped, but the follower then cancels and waits up to its five-minute grace. Capture awaits it before saving the incident.
>
> REACHABLE AT HEAD: yes, both.
> - Path 5: `crates/ud-exec/src/driver.rs:587-602`; `crates/ud-exec/src/run.rs:6876-6890`, `:6825-6826`.
> - Path 6: `run.rs:6839`, `:7049-7055`, `:7075-7078`; `crates/ud-exec/src/dispatch.rs:111`; `crates/ud-exec/src/commands/follow.rs:740-770`; `crates/ud-exec/src/commands/bound.rs:251-254`.
>
> REALISTIC: Path 5 is rare: nine restarted units, and a failed restart that leaves its unit healthy. Path 6 is plausible: a host that drops off during capture.
> REASONING FOR ASTRA:
> - **Path 5 loses one journal, not the incident.**
>   - The record is saved, the host is quarantined and Restore is offered as before.
>   - The failed restart's command and result are in the update log (`run.rs:6915-6940`).
>   - The failure text names the unit (`driver.rs:599-601`, `run.rs:5790-5792`).
>   - `omitted` lists the unit (`run.rs:6860`).
> - **Path 6 delays the save; it does not lose it.**
>   - While the follower waits, the run has not ended. The row's Update stays hidden (`crates/ud-web/src/view_updates.rs:433-439`), and the system row has no automatic restore, so nothing changes on the host.
>   - The partial record is then saved (`run.rs:7049-7067`).
>   - The halt is returned (`run.rs:7068-7070`), the run becomes uncertain (`run.rs:7411-7422`) and the host counts as unknown (`run.rs:7469-7476`).
>   - The same follower grace bounds every run's capture read (`run.rs:6698`), so this is not new in Batch 4.
>   - I didn't read startup recovery for a desk that dies during the wait.
>
> RESIDUAL RISK: The incident can lack the one journal a later firefight would want; the omission is named in the record. The incident can also appear up to about five minutes late, with the run shown as still running meanwhile.
> CAN IT WAIT PAST THE NEXT GATE: yes. Acceptance case A15 (journal unavailable during capture) exercises the partial record. The journals matter most at Stage 2, when firefights read them.

---

## Gemini 4 Carbon's verdicts

> ISSUE: A
> VERDICT: critical
> BAR CLAUSE: a lost or unusable backup, or a restore that runs over the wrong state (and an unrecoverable change through the desk)
> FAILURE SCENARIO: On a Debian host with an in-scope, checker-accepted `container` card whose service uses `restart: always` (or `unless-stopped`) and has no Docker `HEALTHCHECK` (`healthcheck == false`), the owner clicks Update on `System packages`. `apt-upgrade-system` upgrades `docker-ce`, `containerd`, or a kernel/network package, causing that container to crash-loop every few seconds. Immediately after the upgrade, `verify_system` runs sample 1 while the container is briefly `"running"` before crashing (`restart_count > 0`). `compose_running` passes with no baseline, `verify_system` exits on sample 1, marks the run `updated`, overwrites `kept`, and releases the host lock. Because `system-packages` has no automatic restore and no row-level Restore, owner-started Restore is only reachable from a quarantined hold; releasing the hold makes this run's `.deb` backup unusable through the desk and exposes the prior kept backup to pruning. Conversely, on owner-started Restore after a quarantined failure, `system_restored` takes one sample with no baseline (and Path 1 skips `compose_binding` for container `http`), confirming `failed_restored` and lifting quarantine while the container remains broken or unbound.
> REACHABLE AT HEAD: yes — `update-desk/crates/ud-exec/src/verify.rs:328` passes `None` baseline to `compose_stability`; `update-desk/crates/ud-exec/src/run.rs:6149` exits `verify_system` on sample 1, `:5800-5807` calls `keep_backup` and concludes `UPDATED` without quarantine, `:6335-6368` drops `ComposeReport` and hits `None => {}` at `:6367` without `verify::compose_binding`, `:6419-6426` runs `system_restored` with `samples: 1`, and `:5482` releases quarantine on `FAILED_RESTORED`; `update-desk/crates/ud-store/src/recovery.rs:93, 405-417` restricts Restore to quarantined holds or catalog records.
> REALISTIC: Yes for Path 2: Linux servers commonly run Docker Compose apps without custom `HEALTHCHECK` directives alongside apt-managed Docker/OS packages, and crash-looping containers routinely spend seconds in `"running"` during startup. Path 1 alone is rarer (requires losing the published port while another local listener answers the expected HTTP check), but sits in the same check.
> SMALLEST FIX: In `tracked_checks` (`update-desk/crates/ud-exec/src/run.rs:6335-6368`), keep `ComposeReport` and call `verify::compose_binding` when both `t.compose` and `t.http` are `Some` (matching `:3423-3438`). In `verify_system` (`:6132-6160`) and `system_restored` (`:6418-6432`), retain per-record `ContainerIdentity` baselines across `VERIFY_WINDOW`, polling the full window whenever `sys.tracked` has a `compose` check and passing each baseline to `verify::compose_stability`.
> WHY EARLIER ATTEMPTS MISSED: Attempt 1 filtered `tracked` items to apt cards only. Attempt 2 added `TrackedCompose` and one-shot `compose_running` inside `tracked_checks` alongside one-shot `service` and `process` reads, overlooking that DESIGN 14.13 (`update-desk/docs/DESIGN.md:17473-17496`) establishes container health without a Docker healthcheck via multi-sample stability across the verification window and binds container `http` ports from `ComposeReport` rather than `SystemServiceReport`.
>
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: During `verify_system`, sample 1's whole-set `deb-installed` read (`post-installed-set`) sees excluded package `X` installed at frozen version `V`, setting `decisive = false`. In the sub-second gap before sample 1's named `deb-installed` read (`post-check`), an outside root process removes `X`. `post_checks` fails sample 1 (`"the excluded X is not at its frozen version V"`), but since `decisive` is `false`, `verify_system` sleeps 10 seconds for sample 2. If the outside root process reinstalls `X` at exact version `V` before sample 2's whole-set read, sample 2 sees `S`, `X`, `effects`, `dpkg --audit`, the whole installed set, and health checks all pass, calls `keep_backup`, and ends `UPDATED`. (If that removal occurs on the final sample without reinstall, verification still fails and quarantines the host, omitting `X` only from the `not_restorable` note.)
> REACHABLE AT HEAD: yes — `update-desk/crates/ud-exec/src/run.rs:6194-6214` computes `decisive` only from `post-installed-set` before `read_dpkg_until("post-check", ...)` (`:6231`) and `ud_core::system::post_checks` (`:6274`, `update-desk/crates/ud-core/src/system.rs:327-330`); `:6148-6159` retries when `!decisive`, and `:5810, 5976-5995` derives `lost` packages solely from `STEP_INVENTORY`.
> REALISTIC: No. Update Desk holds its exclusive host-operation lock. Reaching `UPDATED` requires an external root operator to remove `X` in the ~1-second gap between two consecutive `dpkg-query` calls and reinstall `X` at its exact older frozen version `V` within 10 seconds while leaving `dpkg --audit` and the whole installed set clean.
> REASONING FOR ASTRA: If an outside removal of `X` persists to the next poll, sample 2's `post-installed-set` read (`update-desk/crates/ud-exec/src/run.rs:6195-6214`) detects `X` missing against `before`, sets `decisive = true`, records `STEP_INVENTORY`, skips `keep_backup`, and quarantines the host (`:5809-5828`). If the removal happens on the final sample without reinstall, `post_checks` (`update-desk/crates/ud-core/src/system.rs:327-330`) still fails verification, skips `keep_backup`, and quarantines the host. Reaching `UPDATED` requires an outside root remove-and-reinstall to exact frozen version `V` within one 10-second poll that leaves all compared packages, `dpkg --audit`, and `record_baseline` (`:5795`) in their expected states — an outside same-version round-trip that DESIGN 15.2.8 (`update-desk/docs/DESIGN.md:18354-18356`) already classifies as undetected/out of scope.
> RESIDUAL RISK: A 10-second outside root remove-and-same-version-reinstall ends `UPDATED` with all packages at their expected versions; a final-sample outside removal of `X` quarantines the host showing `"the excluded X is not at its frozen version V"` on the row and incident, omitting only the cannot-bring-back note for already-excluded `X`.
> CAN IT WAIT PAST THE NEXT GATE: yes. It requires concurrent manual root dpkg surgery during verification and does not affect the test VM acceptance suite.
>
> ISSUE: C
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: During the daily host-bound check on a Debian host with either an installed foreign-architecture package (`system_vector_multiarch`) or more than 64 pending upgrades (`system_vector_too_large`), the wrapper's `apt-plan-system` verb writes the refusal into `Outcome.refused` and exits with status `1` (`service_result = "exit-code"`, `exit_status = "1"`). `system_vector` calls `query_outcome` with `keep_refused = true`, which skips the early `!keep_refused` refusal branch but still requires `service_result == "success"` and `exit_status == Some("0")`. `query_outcome` therefore returns `Ok(Err("its unit did not end cleanly"))` instead of the sealed `Outcome`, and `system_vector` records `Unusable("the read of the host's pending packages did not finish (its unit did not end cleanly)")`, dropping the specific refusal code.
> REACHABLE AT HEAD: yes — `update-desk/crates/ud-root/src/step.rs:575, 601, 2266-2268, 2444` exits `1` whenever `o.refused.is_some()`, recorded as `exit-code` / `"1"` by `update-desk/crates/ud-root/src/lib.rs:785-809`; `update-desk/crates/ud-adapters/src/checker_root.rs:273-291` rejects non-zero exit status even when `keep_refused` (`:555`) is `true` (hidden in unit tests because the fake at `:1472` hardcodes `exit_status: "0"`).
> REALISTIC: Yes on real Debian servers (for example when `i386` multiarch is enabled or >64 packages are pending after a point release), though not hit on a single-architecture test VM with small synthetic updates.
> REASONING FOR ASTRA: Although `query_outcome` (`update-desk/crates/ud-adapters/src/checker_root.rs:282-291`) drops the specific `Refusal` code when the unit exits `1`, `system_vector` (`:560-565`) still converts that `Err` into `Ok(SystemVectorRead::Unusable(...))`. `scheduled.rs` (`update-desk/crates/ud-web/src/scheduled.rs:315-317`) still persists an unusable vector via `record_unusable_system_vector`, which withdraws any prior offer in `system_view` (`update-desk/crates/ud-web/src/view_updates.rs:386-387, 411-416`, leaving `view.form = None`) and rejects stale or direct `POST /updates/system` clicks inside the transaction (`update-desk/crates/ud-store/src/clicks.rs:1099-1110`). No unsafe click or update can occur; only the unavailable row's diagnostic reason is generic.
> RESIDUAL RISK: On a multiarch host or one with >64 pending packages, the unavailable row displays `"the read of the host's pending packages did not finish (its unit did not end cleanly)"` instead of naming foreign architecture or >64 pending packages. The row remains visibly disabled and unclickable.
> CAN IT WAIT PAST THE NEXT GATE: yes. The row already fails closed and withdraws prior offers, and Stage 1 VM acceptance runs native-architecture packages within the 64-package limit.
>
> ISSUE: D
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: Two post-failure capture paths remain. In Path 5, a system click lists nine tracked units for restart (`u1`..`u9`); `u1`..`u8` restart cleanly, while `restart-9` (`u9`) fails in the driver yet `u9` stays `active (running)` during `verify_system`. Because `journal_order` prioritizes only records with `ok != true` in `STEP_VERIFY`, all nine units share rank `1` and the 8-unit cap omits `u9`'s journal. In Path 6, capture starts a read-only wrapper verb (`journal-read`, `deb-installed`, or `host-facts`) with e.g. 15 seconds left before `capture_end` (120s) and SSH contact drops; at `capture_end`, `follow_root` begins cancellation and waits through production `COMMAND_GRACE` (5 minutes) before marking the command `uncertain` and saving the partial incident (~7 minutes total).
> REACHABLE AT HEAD: yes — Path 5: `update-desk/crates/ud-exec/src/driver.rs:588-603`, `update-desk/crates/ud-exec/src/run.rs:5790-5792`, and `:6825-6826, 6876-6906` (`journal_order` inspects only `STEP_VERIFY`, capped at `CAPTURE_JOURNAL_UNITS = 8` at `:934`). Path 6: `update-desk/crates/ud-exec/src/run.rs:6839, 7049-7078` awaits `follow_root` (`update-desk/crates/ud-exec/src/commands/follow.rs:764-785`), whose `Recovery::by` (`update-desk/crates/ud-exec/src/commands/bound.rs:250-253`) adds 5-minute `COMMAND_GRACE` (`update-desk/crates/ud-exec/src/dispatch.rs:111`).
> REALISTIC: Path 5 is rare (needs >=9 restarted tracked units where the 9th alphabetically fails restart yet remains active and healthy). Path 6 is realistic if a host loses power or network mid-capture.
> REASONING FOR ASTRA: Both paths run strictly read-only verbs after verification has already failed; neither can mutate the host, lose a backup, skip quarantine, or restore over unknown state. In Path 5, `driver.step_failed()` still fails the run (`update-desk/crates/ud-exec/src/run.rs:5790-5792`), `capture_ledger` (`:6915-6944`) records the failed `restart-9` command and error in `update_log` and `health`, `journal` lists `u9` in `omitted` (`:6860`), `keep_backup` is skipped, and the host is quarantined with Restore offered (`:5820-5828`). In Path 6, the exclusive host lock stays held throughout the 5-minute grace; on expiry, `Store::command_uncertain` quarantines the host, `capture_rest` saves the partial incident (`:7049-7070`), and `Halt::Uncertain` blocks automatic restore (`:5665-5676`). A desk crash during that wait still recovers the unfinished ledger command to `uncertain` and quarantined.
> RESIDUAL RISK: With >8 restarted units, a failed-restart unit's journal text can be omitted (explicitly named in `omitted`, with its restart error still in `update_log` and `health`). A mid-capture SSH outage can delay incident saving by up to 5 minutes while keeping the host locked and quarantined.
> CAN IT WAIT PAST THE NEXT GATE: yes. Firefighting is gated to Stage 2 (`update-desk/docs/DESIGN.md:18845`), and Stage 1 VM cases A8 and A15 are unaffected.

---

## Part 2 — Astra's confirmation and the next round (P340)

The record is `astra-p340.md`, reviewed at HEAD `c7d9a1e`.

| Issue | Astra in P340 | Outcome | Gate |
|---|---|---|---|
| A | **Partial** after the final fix (`7f986a3`, `396052b`): paths 1 and 2 pass; new findings 1 and 2 | **To the owner**, with Fable's, Carbon's and Astra's views | Batch 5 waits |
| B | **Confirms** not critical | Deferred | Before the first real-server system-package update |
| C | **Confirms** not critical | Deferred | Before the first real-server rollout |
| D | **Confirms** not critical (both paths) | Deferred | Before Stage 2's incident logins |

- **Issue A's remaining paths (P340 new findings 1 and 2):**
  1. A restart within the sampling margin, after the last admitted
     sample, is not seen before the verdict, on Update and Restore.
  2. Restore reads the covered packages before its health watch, so an
     outside apt upgrade during the watch can still end *restored and
     confirmed* and release quarantine.
- **What happens next:** the owner decides on issue A. There is no further
  fix attempt without that decision.
