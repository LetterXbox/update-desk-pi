# Issue resolver: P333 findings 1, 3, 4 and 5 (not critical; A fixed by the owner's decision, B and C deferred with Astra's confirmation)

- **Why escalated (the owner's rule, 2026-11-21):**
  - **A, P331-1 (P333 finding 1):** the final attempt after Astra rejected
    "not critical" on P325-2, so the owner decides, with all three views.
  - **B, P331-5 (P333 finding 3):** the second attempt failed.
  - **C, P331-6 (P333 findings 4 and 5):** the second attempt failed.
- **What was judged:** HEAD `6dc93ed`, the code reviewed in P333.
- **Judges:** Claude Fable 5.2 (high) and Gemini 4 Carbon (high), each in
  its own checkout. Both were read-only and neither saw the other's answer.
- **Verdicts:** both judges found all three **not critical**.
  - **A:** the path is real as code. It needs a successful service outcome
    written by a wrapper older than `2ebdc90`. No such record exists
    outside rolled-back test VMs, because the project was never released.
    And a desk signs only for its own release's wrapper. Both judges give
    the same small fix: count a changed outcome as settled only if it
    recorded its units, so an older success falls into the existing
    "units not recorded" bar.
  - **B:** a conformance gap with DESIGN, not a host-safety gap. The
    frontend lock is held from the comparison through submission, and the
    request reserve is enforced. The fix is about two lines.
  - **C:** edge cases need shared-UID split mounts, PID reuse within
    microseconds, or a state path remapped mid-handshake. An orphan runs
    no command, and a restarted desk never attaches to an old socket.
    Fable: close it before Stage 2, when incident logins could ride a
    master. DESIGN's "at most until the next desk start" overstates the
    bound.
- **Decisions:** see Part 3.

---

## Part 1 — Claude Fable 5.2

> File references are relative to `update-desk/`. I read the code only: no builds, tests, edits or host contact.
>
> ```
> ISSUE: A
> VERDICT: not critical
> BAR CLAUSE: none (as code it would be "a restore that runs over the wrong state", but no realistic installation can hold the input)
> FAILURE SCENARIO: A ledger holds a `service restart` success written by a wrapper older than 2ebdc90: `complete: true`, `changed: true`, no `job_units`. That wrapper did not wait for an unordered wanted helper on success. The health check fails; the desk and wrapper are replaced in place by HEAD while the helper's start job still runs. The owner clicks Restore. `unsettled_units` skips the row, `quiescent` sends no status read, and the path restore can replace a directory the helper is writing.
> REACHABLE AT HEAD: yes, as code. `crates/ud-exec/src/run.rs:5073-5077` takes finished + ended + complete as settled before `job_units` is read at `:5083`. `crates/ud-root-proto/src/reply.rs:1257` defaults the field to empty.
> REALISTIC: no. Three things must hold together:
>   - A ledger row from a pre-2ebdc90 wrapper. None was released, and test VMs start from a clean snapshot.
>   - That ledger survives an in-place upgrade to HEAD.
>   - The helper's job is still running after the upgrade.
>   No HEAD code produces such a row. The wrapper records the walked units before every submission (`crates/ud-root/src/service.rs:852-860`), and the walk always contains the target. A HEAD desk signs only for a wrapper whose hash is its own trusted release (`crates/ud-adapters/src/root.rs:867-875`, `:913`), so it can't drive an older wrapper. The empty `job_units` builders at `root.rs:3358` and `:4956` are test code.
>   Two things would flip this: a ledger from before 2ebdc90 carried into a real installation, or a release whose trusted wrapper predates 2ebdc90.
> REASONING FOR ASTRA: The path is as you describe, and I don't dispute the code reading. The verdict rests only on the input. An empty-`job_units` success can be written only by a build that was never shipped, and the desk refuses to sign for any wrapper but its own release. Every success a released desk can record carries the closure. The restore-stop's own job wait (`service.rs:916`) narrows the path for a directly wanted helper, but I don't rely on it: a stop that fails without a mismatch only adds a note (`run.rs:4199-4208`).
> SMALLEST FIX (asked for): in `unsettled_units`, count a row as settled only if `!o.changed || !o.job_units.is_empty()`. A legacy success then falls into the existing "units not recorded" bar (`run.rs:5083-5092`), leaving Accept only. That is about three lines, plus your test: a serialized pre-change success row with a live helper, asserting no restore mutation is sent. It is cheap enough to do now.
> RESIDUAL RISK: none in a released installation. A developer ledger carried across 2ebdc90 could hit it silently; nothing on the page would show it.
> CAN IT WAIT PAST THE NEXT GATE: yes. The gate starts from a clean snapshot with HEAD binaries.
> ```
>
> ```
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: On a fresh 900 s request, judgement passes at 175 s and the provisional write returns at 185 s. The post-write check sees 300 + 120 + 30 s still fit, and the action is submitted 5 s after the 180 s window closed.
> REACHABLE AT HEAD: yes. `judged` computes `min(first + RETRY_WINDOW, request_end − reserve)` at `crates/ud-root/src/service.rs:398-402` and keeps it local. The post-write check at `:873` tests only the reserve.
> REALISTIC: yes, but only with a storage stall of seconds during one small write.
> REASONING FOR ASTRA: The 180 s window is measured from the first attempt, so it bounds how long the wrapper keeps retrying. It does not bound how old the judged view is at submission. That age equals the write's duration with or without the check. A judgement at 5 s followed by a 170 s stall passes both limits with a view just as stale. Two things matter for safety, and both hold:
>   - dpkg's frontend lock is held from the comparison through the submission (`_held`, `:847`), so the package comparison still stands.
>   - The action, job wait and margin fit inside the request, enforced at `:873`, so the wrapper is not killed mid-action.
>   The late submission is still the owner-authorised action against the compared package state. DESIGN does promise more than the code does: 15.2.8 "Where it is checked" says nothing is submitted past the deadline, and one of its two limits is not rechecked. That is a conformance gap, not a host-safety one.
>   Fix, about two lines: return the deadline from `judged` and test `now >= deadline` beside `:873`, plus your case where the window expires while the reserve still fits.
> RESIDUAL RISK: a unit action can start up to the stall's length after the 180 s window. The log shows it only through timestamps. Unit views can be stale by the stall, which the missing check would not prevent in general.
> CAN IT WAIT PAST THE NEXT GATE: yes.
> ```
>
> ```
> ISSUE: C
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO:
>   - Finding 4, a wrong kill. A second same-user process in the same PID namespace has an argv naming `ControlMaster=yes` and an identical `ControlPath` text (another mount namespace). Or a matched PID is reused between the read and the signal. The sweep sends it SIGKILL.
>   - Finding 5, a missed master. The state directory is reached by another pathname at restart while an old master is still authenticating, or a `/proc` read fails. The orphan survives and later publishes its socket.
> REACHABLE AT HEAD: yes, as code. In `crates/ud-adapters/src/transport/ssh.rs`: the match is textual at `:460-466`, the kill is by number at `:468`, read errors are skipped at `:450-459`, and any `stat` error counts as gone at `:475-476`.
> REALISTIC: barely.
>   - Finding 4 needs a twin desk with the same user, PID namespace and path text, or PID wrap-around within microseconds.
>   - Finding 5 needs the state path remapped during the seconds an orphan is authenticating, or a `/proc` read error on an own-user process.
> REASONING FOR ASTRA: Judge it against the harm in P330-9: an authenticated master outliving its desk. Your required fix there allowed documenting the lifetime as an alternative.
>   - A missed orphan carries exactly one pinned login (`:559-598`). Only the desk's own user can reach it, and that user already holds the identity.
>   - A HEAD desk refuses a socket it did not start (`live_master`, `:681-685`) and falls back, noted.
>   - If the orphan publishes during the new master's opening (`:738`), the tag digest makes it the same user, host, port, identity and `known_hosts`, so no command reaches another target or account.
>   - With a remapped path the tag differs, so it is never used. The next start finds it answering and admits no SSH run (`:522-527`), a visible stop.
>   - A wrong kill hits a process of the desk's unprivileged user on the desk machine, before any run is admitted. A twin desk's run would lose its transport and go to reconciliation, since requests run as bounded units on the host.
>   - Nothing here changes a managed host, touches a backup or passes an approval gate. Firefight grants are Stage 2 (`docs/PLAN.md:102`), so no incident login rides a master yet.
>   I agree with your containment ruling as fact: the scan establishes neither launch ownership nor verified death. DESIGN's "at most until the next desk start" overstates it and should be reworded.
> RESIDUAL RISK: an orphaned authenticated session can persist with no idle bound until its connection ends. It is invisible until a later start refuses SSH. A wrongly killed same-user process is very unlikely, and nothing would show it.
> CAN IT WAIT PAST THE NEXT GATE: yes. Close it before Stage 2, when root-for-incident logins make an orphaned session matter. A launch record written before spawn plus a pidfd, or required supervision, would do it.
> ```

## Part 2 — Gemini 4 Carbon

> ISSUE: A
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: Suppose SQLite's `run_commands` held a completed `service restart` written by the pre-`2ebdc90` wrapper (`changed: true, complete: true, refused: None`, no `job_units`), where the restarted unit pulled in a slow unordered `Wants=` helper writing into a covered directory, followed by a failed health check. If that installation upgraded in place to HEAD while the helper job was still running and the owner clicked Restore, `Outcome` decodes `job_units` as `[]` (`update-desk/crates/ud-root-proto/src/reply.rs:1257-1258`), `unsettled_units` treats `complete: true` as settled (`update-desk/crates/ud-exec/src/run.rs:5073-5078`) before checking `job_units` (`:5083-5086`), `restore-stop` of the target need not stop the unordered helper, package versions match, and `restore path` (`:4265-4280`) replaces the directory under an active writer. As isolated code over arbitrary `Outcome::valid()` data (`reply.rs:1485,1688`), this path would cross "a restore that runs over the wrong state".
> REACHABLE AT HEAD: partly — `unsettled_units` (`update-desk/crates/ud-exec/src/run.rs:5073-5078`) and `Outcome::valid` (`update-desk/crates/ud-root-proto/src/reply.rs:1485,1688`) accept `changed: true, complete: true, job_units: []`, but HEAD's wrapper never writes it: `safe` always inserts the target unit (`update-desk/crates/ud-root/src/service.rs:118,138-143`), `perform` populates non-empty `o.job_units` (`:852-857`) before `o.changed = true` (`:858`), and `jobs_settle` waits under the lock on success (`:916-923`). Additionally, `scope_current` (`update-desk/crates/ud-adapters/src/root.rs:913-916`) refuses signing unless the host wrapper's SHA-256 matches the desk's trusted release.
> REALISTIC: No. Update Desk has never been released, Stage 1 is still unshipped, and disposable test VMs roll back to a clean snapshot before every session. No pre-`2ebdc90` database exists anywhere, and hitting this would require upgrading an unreleased build in place while an old unordered helper job remained active.
> REASONING FOR ASTRA: Because no pre-`2ebdc90` `desk.db` exists outside rolled-back VM snapshots, and HEAD's `service::perform` (`update-desk/crates/ud-root/src/service.rs:118,139,852-860,916`) plus wrapper SHA-256 pinning (`update-desk/crates/ud-adapters/src/root.rs:913`) cannot emit a `changed: true` service outcome with empty `job_units`, no realistic installation can reach `unsettled_units` with an unrecorded closure. Smallest safe fix: in `update-desk/crates/ud-exec/src/run.rs:5075`, change `outcome.is_some_and(|o| o.complete)` to `outcome.is_some_and(|o| o.complete && (!o.changed || !o.job_units.is_empty()))`; pre-submit refusals have `o.changed == false`, whereas any `changed: true` outcome lacking `job_units` falls through to `:5083-5092` and bars Restore (optionally also require `!self.changed || !self.job_units.is_empty()` for `"service"` in `Outcome::valid` at `update-desk/crates/ud-root-proto/src/reply.rs:1681-1690` after updating synthetic test fixtures).
> RESIDUAL RISK: None on clean Stage 1 VMs or any first release; only a synthetic or pre-`2ebdc90` development database replayed during a live helper job would skip closure quiescence instead of barring Restore.
> CAN IT WAIT PAST THE NEXT GATE: yes
>
> ISSUE: B
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: On a fresh 900-second `service` action request (`RUNTIME_MAX_SECS = 900`, `update-desk/crates/ud-root-proto/src/lib.rs:80`), `judged` computes `deadline = min(first + 180s, request_end() - 450s) = first + 180s` (`update-desk/crates/ud-root/src/service.rs:397-402`). Suppose `unit_view_stale` retries finish and `judge` succeeds at `t = 175s` (`< 180s`, passing `:425`), then `state::write_outcome` (`:860`) stalls 10s on `fsync`, returning at `t = 185s`. The post-write check at `:873` tests only `Instant::now() + ACTION + SETTLE + MARGIN > request_end()` (`185 + 300 + 120 + 30 = 635 <= 900`), omitting `first + RETRY_WINDOW`. The wrapper spawns `systemctl` at `:885` five seconds past the disclosed 180-second retry window.
> REACHABLE AT HEAD: yes — `judged` (`update-desk/crates/ud-root/src/service.rs:390-402,425`) does not return `deadline`, `:873` checks only the `request_end()` reserve after `state::write_outcome` (`:860`), and `a_stalled_write_past_the_deadline_submits_nothing` (`update-desk/crates/ud-root/tests/root_ns.rs:22558-22570`) sets `request-elapsed = 565`, exercising only `request_end()` expiry.
> REALISTIC: Rare, though physically possible if ~175s of stale-view retries coincide with a multi-second local filesystem `fsync` stall on `<id>.outcome` and `REQUESTS_DIR`.
> REASONING FOR ASTRA: Exceeding the 180-second `RETRY_WINDOW` during `state::write_outcome` cannot cause an unguarded mutation, package drift, or truncated settlement. First, `judged` (`update-desk/crates/ud-root/src/service.rs:333-373,847`) already validated the unit closure, queued jobs, and settled comparison vector under `dpkg`'s frontend lock, and `_held` (`:847`) retains that lock continuously across `write_outcome` (`:860`), `systemctl` (`:885`), and `jobs_settle` (`:902,916`), preventing cooperating package changes. Second, `:873` strictly enforces `Instant::now() + ACTION + SETTLE + MARGIN <= request_end()`, preserving the full 300s action, 120s closure-settle wait, and 30s margin before `RuntimeMaxSec=900` (`update-desk/crates/ud-root/src/systemd.rs:100`) can terminate the unit. Even when `judge` succeeds on attempt 1 at `t = 1s`, the design already permits a durable write up to `t = 179s`; `RETRY_WINDOW` (`update-desk/docs/DESIGN.md:18087-18090`) caps retry latency, not host safety.
> RESIDUAL RISK: Under heavy disk contention after ~175s of retries, a unit action can submit after second 180 (up to second 450 of a fresh 900s request) rather than refusing `unit_query_failed`. Execution and retries remain recorded in the outcome and log.
> CAN IT WAIT PAST THE NEXT GATE: yes
>
> ISSUE: C
> VERDICT: not critical
> BAR CLAUSE: none
> FAILURE SCENARIO: At startup (`update-desk/crates/update-desk/src/main.rs:523`), `sweep_leftover_masters` (`update-desk/crates/ud-adapters/src/transport/ssh.rs:432-533`) scans `/proc` for same-UID processes (`:454`) whose `cmdline` (`:457`) has `ControlMaster=yes` (`:461`) and `ControlPath=<dir>/m-<16 hex>` (`:462-465`), sending `SIGKILL` (`:468`). Two edge classes exist: (1) two services sharing UID and PID namespace with distinct directories mounted at the identical `--state` path can kill each other's `ssh` master, or microsecond `pid_max` reuse between `:457` and `:468` after simultaneous orphan exit can `SIGKILL` another same-UID process; (2) bind-mounting `--state` at a new pathname across an unsupervised crash while `ssh` authentication is paused before socket bind (`:724-738`), or `/proc` read errors skipped/counted as death (`:450,457,475-476`), lets startup admit SSH work while an opening `ssh -N` child survives.
> REACHABLE AT HEAD: yes — `sweep_leftover_masters` compares paths textually and signals raw PIDs (`update-desk/crates/ud-adapters/src/transport/ssh.rs:454-473`), ignores `/proc` enumeration/cmdline errors (`:450,457`), treats any `stat` error as gone (`:475-476`), and sees no socket while `open_master` awaits authentication (`:507,724-738`).
> REALISTIC: Practically unreachable in standard deployments. Under `systemd`, unit stop/restart kills the control group. Without supervision, PID reuse requires `pid_max` wraparound onto the desk's UID within microseconds of simultaneous orphan exit at startup, and mount-path cases require shared-UID/shared-PID split mounts at the identical `--state` path (`instance.lock` blocks shared directories at `update-desk/crates/ud-store/src/lib.rs:506-510`) or moving `--state` mid-crash during a 15s handshake.
> REASONING FOR ASTRA: Neither class can corrupt a managed host, mix SSH logins, or bypass approval. On the surviving-master path, `Mux::Master` invokes `ssh` with `-N`, `ClearAllForwardings=yes`, `ForwardAgent=no`, `PermitLocalCommand=no`, and no remote command (`update-desk/crates/ud-adapters/src/transport/ssh.rs:28-30,130,203`), so an orphan runs nothing. Furthermore, the sole production caller of `with_mux` (`update-desk/crates/ud-web/src/pi_runs.rs:270,286`) creates a fresh 128-bit random `run-<token>.known_hosts` per run transport, which `mux_socket` (`ssh.rs:586-598`) hashes into `m-<tag>`; a restarted desk always uses a new socket tag (and `live_master` at `:658,681` rejects unowned sockets), so no command attaches to an old master, while host-side account transitions revoke sessions independently (`update-desk/docs/DESIGN.md:362-365`). On the `SIGKILL` path, `sweep_leftover_masters` runs locally as the desk's unprivileged UID (`ssh.rs:454`), where same-UID isolation is a non-goal (`DESIGN.md:65`); killing another desk's `ssh -N` master triggers `ud-mux-not-attached-<token>` fallback (`ssh.rs:95-101,909-923`) or marks an in-flight command `uncertain`, quarantining safely.
> RESIDUAL RISK: In non-standard mount-namespace or unsupervised crash edge cases, an idle `ssh -N` connection can linger (holding one remote `logind` session) or a same-UID local process could receive `SIGKILL` on microsecond PID wraparound; interrupted runs surface visibly as recorded fallbacks or `uncertain` quarantines.
> CAN IT WAIT PAST THE NEXT GATE: yes

## Part 3 — Decisions

- **A (P331-1):** the owner decided (2026-11-21) to make the judges' fix: a
  changed outcome counts as settled only if it recorded its units. It
  goes into the next code round, with a test of a legacy success while
  a helper is live.
- **B (P331-5):** Astra confirmed it not critical in P334, and it may stay
  open past A1–A21. The two-line fix also goes into the next round, since
  it is cheap. If that fix doesn't pass, B is deferred and must close
  before the first release.
- **C (P331-6):** Astra confirmed it not critical for Stage 1 in P334.
  It is deferred, and must close before Stage 2's incident logins are
  enabled. DESIGN's crash-cleanup wording is changed as P334 requires.
