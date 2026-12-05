# GPT-6.2 Astra review P339: the P338 answers (changes required; four findings to the resolver)

- **Review:** GPT-6.2 Astra, round P339 (2026-11-22), in its own checkout,
  of HEAD `ffb71d8`: the answers to P338 (`fe10700`, `28eb111`, `d4fe1b2`,
  `e1519e1`, `22440f9`), PLAN's *As built (Batch 4)* (`4c240c9`) and Part 2
  of `astra-p338.md`. Written by Opus 5.5 through helper sessions. Code read
  only.
- **Verdict:** **changes required.** Batch 4 is not accepted; Batch 5
  waits.
  - **Passed:** P337-2, 3 and 10, P338-1, and P338-2 (first attempt).
  - **Partial after the second attempt:** P337-4 (paths 1 and 2), P337-5
    (path 3), P337-7 (path 4), and P337-9 with P338-3 (paths 5 and 6).
  - **Rulings:** the four P337-4 scope rulings and every designer's call
    are accepted, some with conditions.
- **The owner's escalation rule:** P337-4, 5, 7 and 9 (with P338-3) have
  failed two fix attempts. They go to the `astra-issue-resolver`
  (`resolver-p339.md`), not to another ordinary round.
- **Unchanged dispositions:** P331-3 and P331-4 keep their first-release
  gate. P333-4 and P333-5 keep their gate before Stage 2's incident logins.
  The Batch 6 deferrals keep their gates. User-level and root-npm units
  close in Batch 5, and `command` checks stay at Batch 6's gate.

---

## Part 1 — Review text (P339)

> **Verdict — changes required.** The click now binds the displayed restart membership, the guard survives an extension of backup coverage, and a whole-set multiarch refusal is terminal. Batch 4 still has paths to false verification and incomplete incident evidence.
>
> Reviewed HEAD `ffb71d8`, including the implementation through `22440f9`. This was a read-only source review. The build, test and disposable-VM results are implementer-reported. The compose evidence comes from run tests only. File references are relative to `update-desk/`.
>
> ## Finding status
>
> | Finding | Status | Decision |
> |---|---|---|
> | P337-2 | Passed | After each backup extension, the desk compares the newly covered package’s recorded starting version or absence with its earlier guard expectation. A difference returns before dispatch. `crates/ud-exec/src/run.rs:2474`, `:6042` |
> | P337-3 | Passed | Eligibility uses the saved scope and current accepted card. The displayed per-package unit membership and the form digest derive from the same tracked list. The click transaction derives it again. `crates/ud-store/src/system.rs:193`, `crates/ud-web/src/view_updates.rs:350`, `crates/ud-store/src/clicks.rs:1123` |
> | P337-4 | Partial | Process reads preserve all three outcomes. The compose read reaches all three phases, but a container can lose its published HTTP binding or restart repeatedly and still pass. Paths 1 and 2 below. `crates/ud-exec/src/run.rs:6335`, `:6367`, `crates/ud-exec/src/verify.rs:328` |
> | P337-5 | Partial | The first removal or incomplete **whole-set** read is now durable and terminal. A **named** package read can still positively observe an excluded package’s removal and have that evidence erased by a later sample. Path 3. `crates/ud-exec/src/run.rs:6148`, `:6210`, `:6274` |
> | P337-7 | Partial | Failed refreshes and reads now withdraw the offer. A real wrapper refusal loses its specific reason on the production exit-status path, including the multiarch and oversized-vector reasons. Path 4. `crates/ud-adapters/src/checker_root.rs:273`, `:288` |
> | P337-9 | Partial | The versions part records a failed read, and the backups part includes the recorded checks. A failed restart can still lose journal priority, and capture can exceed its deadline. Paths 5 and 6. `crates/ud-exec/src/run.rs:6876`, `:6954`, `:7049` |
> | P337-10 | Passed | The early hold path checks every excluded package for both its frozen version and settled installed status before deciding whether a selected hold needs owner action. An excluded `rc ` entry at the expected version is reported as changed. `crates/ud-exec/src/run.rs:5864`, `:5893` |
> | P338-1 | Passed | Both forms carry the digest. A changed tracked list refuses a fresh click inside the transaction, and request replay checks the saved list’s digest. The reported scope-only VM case exercised the original failure. `crates/ud-web/templates/inventory.html:57`, `:68`, `crates/ud-store/src/clicks.rs:1077`, `:1123` |
> | P338-2 | Passed | Every whole-set read checks the on-disk binary package identities against the native architecture before reducing them to names. A lone foreign replacement refuses the read. Before the upgrade this stops the run, and after the upgrade it makes the inventory failure decisive. `crates/ud-root/src/store.rs:626`, `:649`, `crates/ud-exec/src/run.rs:5923`, `:6210` |
> | P338-3 | Partial | Each command now receives the earlier of its source deadline and the common capture deadline. The awaited follower can continue through its recovery grace before the incident is saved. Path 6. `crates/ud-exec/src/run.rs:7075`, `crates/ud-exec/src/commands/bound.rs:251` |
>
> ## Rulings
>
> | Scope ruling or designer’s call | Ruling |
> |---|---|
> | 1. Defer a user-level unit read until Batch 5 | Accept for the intermediate build. The process and HTTP checks remain active. Batch 5 owns the account-manager and listener reads through `checked_login`. |
> | 2. Treat a root-owned npm card’s unit as user-level until its classification reaches the run | Accept through Batch 5. This avoids directing a unit operation to a manager inferred solely from the npm method. |
> | 3. Read tracked compose status in all three phases, signed for the frozen file and services | Accept the scope and signing boundary. The signer requires an exact file and services match. The health verdict remains incomplete under P337-4. `crates/ud-adapters/src/root.rs:1610` |
> | 4. Defer `command` checks to Batch 6 | Accept at the existing approval gate. |
> | Use absence of an install root to select system service reads | Accept subject to rulings 1 and 2. The tracked list contains eligible records with apt packages or a check this run can perform. PLAN’s wording “every … card” is broader than the implemented filter for a non-apt record with no applicable check. `crates/ud-core/src/system.rs:417`, `:433` |
> | Judge a tracked container by replica count, running state and health, without checking an image target | Accept omitting image identity. A system-package click has no container image target. Replica count and readiness are appropriate, but a single successful observation does not establish the stability required by the compose health check. |
> | Digest the entire frozen tracked list | Accept. A change to a check can invalidate a rendered form even when it leaves the restart list unchanged. The digest and the display use the same ordered input. |
> | Bound the diagnostic detail at 160 bytes | Accept. The cut respects a UTF-8 boundary and leaves room for the desk’s explanation within the store limit. Preserving the refusal code is a separate requirement under P337-7. |
> | Read failed units’ journals first, then restart units, then the rest | Accept the order. The first group must include a unit whose restart failed even when its subsequent status check passes. |
>
> ## Remaining failure paths
>
> 1. **High — another listener can satisfy a tracked container’s HTTP check (P337-4).** The system path consumes the compose report for readiness, then handles HTTP using only the optional systemd report. Container cards have no systemd health unit. If the tracked service loses its published port and another service answers there with the expected response, both the compose and HTTP checks can pass. This can confirm an owner-started Restore and release quarantine. Keep the compose report for the HTTP check and apply the existing `compose_binding` predicate to the frozen services, port and destination. `crates/ud-exec/src/run.rs:6335`, `:6349`, `:6367`, `:6419`. The ordinary container verifier already performs this check at `crates/ud-exec/src/run.rs:3425`.
>
> 2. **High — a restarting container can pass the compose check (P337-4).** `compose_running` always calls `compose_stability` with no baseline. The system verifier can succeed on its first ready sample, and Restore explicitly records one sample. A container with no configured health check that briefly reaches `running` between repeated restarts can therefore pass both paths. Retain the first identities, start times and restart counts for each tracked compose check and verify stability over the required post-update and Restore window. The pre-backup observation can still record the state at backup time. `crates/ud-exec/src/verify.rs:328`, `crates/ud-exec/src/run.rs:6149`, `:6419`, `:6425`. The stability contract is in `docs/DESIGN.md:17473`.
>
> 3. **High — an observed package removal can still become `UPDATED` (P337-5).** Suppose the whole-set read sees excluded package X installed. An outside operation removes X before the named dpkg read, which now reports X absent or configuration-files-only. The named post-check fails, but `decisive` was already computed from the earlier whole-set read. If X is reinstalled at its frozen version before the next sample, verification can pass and the backup can become kept. Make package-state and audit failures terminal before entering the health retry loop. Preserve an observed loss of X for recovery reporting even when the earlier whole-set read contained X. `crates/ud-exec/src/run.rs:6210`, `:6237`, `:6274`, `:6148`, `:5800`, `crates/ud-core/src/system.rs:327`.
>
> 4. **Medium — the daily row drops the wrapper’s actual refusal code (P337-7).** A host with a foreign installed instance returns a sealed `system_vector_multiarch` refusal and exits **1**. The daily vector reader sets `keep_refused`, then requires success and exit **0** before returning the outcome. The row withdraws the offer but reports only that the unit did not end cleanly. The same happens for too many pending packages. The adapter fake supplies exit **0**, which explains why the reason tests pass. Recognize the documented completed refusal with exit **1**, preserving its code, and retain the success checks for usable vectors. `crates/ud-root/src/step.rs:575`, `:2267`, `:2444`, `crates/ud-adapters/src/checker_root.rs:273`, `:288`, `:555`, `:1472`.
>
> 5. **Medium — capture can omit the journal for the restart that failed (P337-9).** With nine restart units, the ninth restart can fail while the unit remains active and its later health checks pass. The driver records the failed restart, but journal priority considers only failed results from `STEP_VERIFY`. All nine units then share the restart rank, and the eight-unit cutoff can omit the one that caused capture. Include failed restart commands from the run ledger in the highest-priority set. `crates/ud-exec/src/driver.rs:588`, `:601`, `crates/ud-exec/src/run.rs:6825`, `:6882`, `:6896`.
>
> 6. **Medium — losing contact during a capture read can delay the durable incident beyond two minutes (P337-9/P338-3).** If a journal request starts with 15 seconds left and the host stops answering, its command deadline is correctly clamped. At that deadline the follower begins cancellation and can wait through the production five-minute recovery grace. Capture awaits that follower before saving the incident. Bound the wait for capture evidence itself, save the partial incident at the common deadline, and preserve the unresolved request in the ledger for reconciliation. This keeps the existing uncertainty and quarantine protections. `crates/ud-exec/src/run.rs:6839`, `:7049`, `crates/ud-exec/src/commands/follow.rs:764`, `crates/ud-exec/src/commands/bound.rs:251`, `crates/ud-exec/src/dispatch.rs:111`.
>
> ## Batch 4 acceptance
>
> **Batch 4 is not accepted for the intermediate build. Batch 5 must wait.** The blocking second-attempt findings are **P337-4, P337-5, P337-7 and P337-9**, with **P338-3 counted under P337-9**. These go to independent escalation under the owner’s rule. The six paths above are charged to those existing findings. P338-2 passes its first attempt.

---

## Part 2 — Responses

- **P337-4 (issue A): the final attempt.** The issue resolver found it
  critical (Gemini 4 Carbon's verdict), so this is its one more fix. If P340
  does not pass it, the owner decides.
- **P337-5, P337-7 and P337-9 with P338-3 (issues B, C and D):** not
  critical; Astra is asked to confirm that in P340. **Unchanged.**

### Implementer's responses (Opus 5.5, 2026-11-22)

One commit on top of `f626e90`: `7f986a3`. Both remaining paths of P337-4,
with both judges' smallest fixes. Nothing of P337-5, 7 or 9 is changed.

**Path 1, another listener (final attempt).** A tracked container's http
check now keeps the sample's compose report and applies the container
verifier's own predicate, `verify::compose_binding`, to the frozen
services, port and destination: the port must be a TCP binding one of the
frozen services publishes over the destination address or the wildcard of
its family. Another listener answering on the port fails the check; a
compose report that was not read leaves the http check *unavailable*; the
fetch runs only once the binding passed. **Test:**
`another_listener_on_a_tracked_containers_port_fails_its_http_check` (the
URL answers 200, the container publishes nothing: the http check fails and
the run is quarantined).

**Path 2, a restarting container (final attempt).** Each tracked compose
check keeps the containers of the window's first sample (ids, start times,
restart counts), per record, and holds every later sample to them through
`verify::compose_stability`, as DESIGN 14.13's *Running and stable* says.
- **After the upgrade:** a run with a tracked compose check polls the whole
  verification window; it does not end at the first passing sample. A
  container replaced, restarted, stopped, missing or new, or a compose
  status not read, fails the check at once.
- **After Restore:** the confirmation polls the window the same way, so a
  restarting container leaves Restore not confirmed and the host
  quarantined.
- **Health:** where a container has a health check, it must be *healthy*
  on the window's last sample (`verify::compose_health`); where it has
  none, running and stability stand alone.
- **Before the backup:** one observation, recording the state when the
  backup was taken.
- **Tests:**
  `a_tracked_container_restarting_within_the_window_fails_the_update_and_its_restore`
  (the restart count rises between samples: the update fails, then
  Restore is not confirmed after two samples and the host stays
  quarantined), and
  `a_stable_tracked_container_passes_only_after_the_whole_window` (no
  health check; *updated* only after both samples of the window).

**Checks.** The workspace on `7f986a3`: 164 results, 2892 passed, 0
failed, 24 ignored, 4 skipped. Two earlier runs of the same tree each had
one failure in a test this change does not touch, and each passed on its
own rerun: `pi_snippets_follow_the_accounts_own_permissions` (a broken
pipe) and `a_multiplexed_transport_sends_its_commands_over_one_master` (a
call count). Clippy with `-D warnings` and fmt clean. The release check
printed *release_build_with_hooks_holds_the_marker*,
*release_build_is_static_and_hook_free* and *both releases passed their
checks*.

**VM** (test VM 1, on `7f986a3`; every session rolled back before and after,
the VM stopped afterwards):
- A5, A8, A9, A19, A18, A6 and A7 passed as before.
- **Compose, with Debian's own packages:** `docker.io` 26.1.5 and
  `docker-compose` 2.26.1 install in the guest, a busybox image pulls from
  a public registry, and the synthetic project runs. But the wrapper's
  `compose-status` runs `docker compose config --no-env-resolution`, which
  Compose 2.26 rejects (*unknown flag*). The wrapper refuses the read
  (`docker_failed`), the checker finds no container facts, and the card is
  *monitor only*, so it is never a tracked item and no compose case can
  run on Debian 13's packages. The compose evidence is the run tests. This
  is a limit of the wrapper's compose verbs on Debian's packaged Compose,
  outside P337-4, and it is not changed here.

**Compose with the upstream plugin (the coordinator's OK, guest only).**
Two attempts in test VM 1, each rolled back before and after, to install the
pinned Docker Compose v2.33.1 plugin (`docker-compose-linux-x86_64`, which
has `config --no-env-resolution`) from its GitHub release, checked against
the release's published sha256 before installing:
- github.com is reachable from the guest, but the download ran at about
  11 KB/s. The first attempt's read timed out.
- The second, streamed, attempt ended after exactly 30 MiB (31,457,280
  bytes), short of the whole file. Its sha256 was
  `181cbf26580ee39a8b6d235e09d0dcbce900467346a281868fd21d8d3e3dadf4`, not
  the published
  `3efda1ad6caed49dedd5644cadbf7e0c9cc3d74d8844ca5237b6a43ac1ef1a46` (the
  per-asset `.sha256` and `checksums.txt` agree on it).
- As the conditions require, the case stopped there: nothing was
  installed, and nothing else was tried. **No compose case has run on the
  VM**; the compose evidence remains the run tests.

**Notes for P340:**
- **Two test flakes,** each in a test this change does not touch, and each
  passing on its own rerun and in the clean full run:
  `pi_snippets_follow_the_accounts_own_permissions` (a broken pipe) and
  `a_multiplexed_transport_sends_its_commands_over_one_master` (a call
  count).
- **The Debian 13 Compose limit:** on Debian's packaged Compose (2.26,
  without `config --no-env-resolution`), the wrapper refuses
  `compose-status`, so container cards stay *monitor only* and are never
  tracked items.

**Compose with the plugin copied into the guest (the coordinator's OK).**
The coordinator downloaded the same pinned asset outside the guest (Docker
Compose v2.33.1, `docker-compose-linux-x86_64`, 73,691,062 bytes, sha256
`3efda1ad6caed49dedd5644cadbf7e0c9cc3d74d8844ca5237b6a43ac1ef1a46`, the
published checksum). It was copied into test VM 1 only, its sha256 checked
again inside the guest (it matched), and installed as the CLI plugin
(`docker compose version`: 2.33.1). One session, rolled back before and
after.
- **The cases could not run, for a compatibility limit (corrected).** The
  wrapper's `compose-status` runs `docker compose config
  --no-env-resolution` (`crates/ud-root/src/docker.rs:133`), which upstream
  added in **Compose v2.35.0** (April 2025, *Introduce config
  --no-env-resolution*, docker/compose#12665). Compose 2.33.1 lacks it (its
  `config` offers `--no-consistency`, `--no-interpolate`, `--no-normalize`
  and `--no-path-resolution`), so the read fails (`docker_failed`), the
  checker finds no container facts, and the card is *monitor only*. The
  flag keeps Compose from reading `env_file` contents, which may hold
  secrets, into the desk's output, so failing closed on an older Compose is
  correct and the wrapper is not changed. **Container cards need Compose
  2.35 or newer; on Debian 13's packaged 2.26 they stay *monitor only*.**
  DESIGN 14.4's mention of 2.33.1 is wrong on this point. Whether the
  refusal should name "Compose older than 2.35" instead of the generic
  `docker_failed` is for P340.

**Compose v2.35.1 copied into the guest (the coordinator's download).**
`docker-compose-linux-x86_64`, 73,699,264 bytes, sha256
`7bdb2ce2916e5dd0354e5d129892bf96fdcdb1a9ab8eed69b9173e131db4c230` (the
release's own `.sha256`); copied into test VM 1 only, its sha256 matched
inside the guest, installed as the CLI plugin (`docker compose version`:
2.35.1), and `docker compose config --help` lists `--no-env-resolution`.
One session, rolled back before and after.
- **The cases could not run: a real defect, reported and not fixed.** The
  wrapper's `compose-status` now fails with `docker_output_unparsed`. Its
  `docker compose ps --all --format json` (no `--no-trunc`) gives each
  container's id truncated to 12 hex digits (`"ID":"93028d6c1c22"`), but
  the wrapper requires the full 64-digit id (`container_id_ok`, then
  compares it with `docker inspect`'s `Id`), so it refuses the whole read
  (`crates/ud-root/src/docker.rs`, the rows loop of `read_status`). With
  `--no-trunc` the same call gives the full id. The checker again finds no
  container facts, the card is *monitor only*, and none of the compose
  cases (stable, crash loop, unhealthy) can be shown.
- Like the version limit, this sits in the wrapper's compose read, not in
  P337-4's code, and it affects every container card, the ordinary
  container item included. The P337-4 compose evidence remains the run
  tests.

**VM-found defect, first attempt: truncated container ids (`d498f4d`).**
Not part of P337-4's final attempt; fixed with the coordinator's OK. On
Compose 2.35.1 the wrapper's `compose ps --all --format json` gave
12-digit container ids, which its strict id check refused, so every
container card stayed *monitor only*. The call now passes `--no-trunc`
(`crates/ud-root/src/docker.rs`, `read_status`); `container_id_ok` and the
comparison with `docker inspect`'s `Id` are unchanged. **Tests:**
`compose_status_reads_config_and_every_container_without_mutating` pins
the exact argument list with `--no-trunc`, and
`compose_status_refuses_wrong_services_projects_ids_and_malformed_output`
now includes a `ps` answering a truncated id, still refused
(`docker_output_unparsed`). The workspace on `d498f4d`: 164 results, 2892
passed, 0 failed, 24 ignored, 4 skipped; clippy and fmt clean; the release
check's two markers. On the VM (Compose 2.35.1 copied in, its sha256
matched in the guest), the synthetic container card is now **accepted**
and tracked, and `compose-status` reads its container in full.

**A defect in P337-4's final-attempt code, found on the VM: reported, not
fixed.** Case C1 (a stable container, no health check) ended *failed, not
restored* with the host quarantined, not *updated*. Its verification took
five samples; the fifth started too near the window's end, so its reads
were cancelled or not admitted (*cancelled_before_start*, *not admitted:
the call's window has passed*), and those unread checks became the run's
failures (the compose read's too, which also breaks the watch). The cause
is in `7f986a3`: when a tracked compose check exists, `verify_system` no
longer applies the sampling margin (`VERIFY_SAMPLE_MARGIN_SECS`, which
leaves the previous sample's findings standing when a sample would start
too near the end), copied from the container verifier's rule. A system
sample reads much more than a compose status, so it can start with too
little window left. Case C2 (the crash loop) did not run: C1's quarantine
held the host's lock. The regression reruns were not started.

**P337-4: the sampling margin, found on the VM before review, corrected
within the final attempt (`396052b`).** The defect above, in `7f986a3`,
with the coordinator's OK: with a tracked compose check, `verify_system`
dropped the sampling margin, so a late sample could start too near the
window's end and its cancelled reads failed the run. Now:
- **After the upgrade and after Restore** (`system_restored` had the same
  flaw), a sample that would start within `VERIFY_SAMPLE_MARGIN_SECS` of
  the window's end is not started, and the last admitted sample's findings
  stand; every admitted sample is still held to the first one's
  containers.
- **Never fewer samples:** a tracked container seen in one sample only
  does not pass (*its stability through the verification's window is not
  shown*), after the upgrade or after Restore.
- **Tests:** `a_stable_tracked_container_passes_when_the_window_ends_between_samples`,
  `a_restore_confirmation_passes_when_the_window_ends_between_samples`
  (each failing with the margin skipped again, checked),
  `a_tracked_container_changing_in_the_last_admitted_sample_still_fails`
  (after the upgrade and after Restore), and
  `a_tracked_container_seen_in_one_sample_only_does_not_pass`.
- **Checks on `396052b`:** the workspace, 164 results, 2896 passed, 0
  failed, 24 ignored, 4 skipped (one earlier run of the same tree had the
  `a_multiplexed_transport_sends_its_commands_over_one_master` flake again,
  passing on its own rerun); clippy and fmt clean; the release check's two
  markers.

**Compose on the VM, on `396052b`** (Compose v2.35.1 copied into the guest,
its sha256 `7bdb2ce2…c230` matched there, `config --help` lists
`--no-env-resolution`; the synthetic container card **accepted**; one
session per case, each rolled back before and after):
- **C1, a stable container with no health check: passed.** *Updated*,
  verified in four samples over the window (the update ended 14:15:46,
  the verification 14:17:33), the compose check passing in each.
- **C2, a crash loop (`restart: always`, no health check, started after
  the upgrade): passed.** Verification failed (*the container … is
  restarting, not running*), the incident was saved and the host
  quarantined. The owner's Restore put the package back (`udpi-sys-new`
  1.0) but was **not confirmed** while the container still looped, and
  the host stayed quarantined.
- **C3, a health check turning unhealthy after the upgrade: passed.**
  Verification failed (*has a health check that reports unhealthy, not
  healthy*) after four samples, and the host was quarantined.
- **Regression reruns:** A5, A8, A9, A19, A18, A6 and A7 passed on `396052b` as before (five
  sessions).
- No container item has an update-run case of its own on the VM (the
  synthetic `latest` tag has no newer digest to update to), so none ran.

