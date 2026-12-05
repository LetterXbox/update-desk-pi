# GPT-6.2 Astra review P333: the P331 answers (changes required)

- **Review:** GPT-6.2 Astra, round P333 (2026-11-21), in its own checkout,
  of `git log e964238..e556a10`: the answers to P331 findings 1, 2, 5 and 6.
  Written by Opus 5.5 through helper sessions. Code read only.
- **Verdict:** **changes required.** Batch 3's intermediate-build
  acceptance is on hold.
  - **Passed:** P331-2, for the reported non-empty Restore path.
  - **Partial:** P331-1, P331-5 and P329-7.
  - **Open:** P331-6, and P325-2's critical remaining path.
  - **New findings:** five. Three are high (one critical) and two medium.
- **The owner's escalation rule:**
  - **P331-1 (finding 1):** this was the final attempt, so the owner
    decides. A successful service outcome recorded by the earlier wrapper
    carries no closure evidence, and the desk treats it as settled.
  - **P331-5 (finding 3) and P331-6 (findings 4 and 5):** second attempt
    failed, so both go to the resolver.
  - **Finding 2:** new (the guarded upgrade and install reload window), so
    this is its first attempt.
- **Containment ruling:** P331-6 doesn't meet the bound. A safe design
  that establishes launch ownership, namespace identity and verified
  death, from launch through restart, can.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P333)

> **P333 verdict — changes required.**
>
> The current wrapper closes the reported unordered-helper and nonempty-Restore reload paths. The desk still accepts an older successful service outcome as proof that the helper settled. That leaves a critical wrong-state Restore path on P331-1’s final attempt. P331-5 and P331-6 also have concrete remaining paths on their second attempts.
>
> I reviewed `e964238..e556a10` read-only. I made no edits or commits, ran no builds or tests, and contacted no host. VM observations below come from the implementer’s Part 2 on `0d2bf64`. File references are relative to `update-desk/`.
>
> | Finding | Status | Basis |
> |---|---|---|
> | P331-1 | **Partial — owner decision** | The current wrapper records the walked canonical IDs before submission and waits on success. Interrupted current requests check the recorded closure. A successful legacy outcome bypasses that check. |
> | P331-2 | **Pass for the reported Restore path** | The frontend lock covers the full vector comparison, signed starting-state check, planning and any reload. A covered version mismatch returns `host_changed` before reload. The package hook compares again after the lock handoff. `crates/ud-root/src/step.rs:1823`, `:1830`, `:1842`, `:1865` |
> | P331-5 | **Partial — escalate** | Output collection is bounded and a late settle result is rejected. The post-write check enforces only one of the two limits that define the submission deadline. |
> | P331-6 | **Open — escalate** | The process scan can miss an opening master and can kill another application’s process. |
> | P325-2 | **Open — critical residual path** | Recovery from a successful legacy service action can restore a directory while the propagated helper is still writing it. |
> | P329-5 | **Reload path passes; reconciliation remains deferred** | The nonempty-Restore fix closes P331-2. P331-3 retains its existing disposition. |
> | P329-7 | **Partial** | The submitted H.1 and H.2 evidence covers interruption and success with the new wrapper. A legacy success still conveys less evidence than the desk assumes. |
>
> ### Findings
>
> 1. **High, critical — a legacy success can authorize recovery over an active writer. Repeats P331-1, P329-7 and P325-2.** The previous wrapper marked a successful target restart complete without waiting for an unordered helper. Consider a persisted run with that success followed by a failed health check. The desk restarts on the reviewed revision while the helper is still initializing a covered directory. The old outcome decodes with an empty `job_units`. `unsettled_units` skips the command at `finished` + `ended` + `complete`, before examining that evidence. On the owner’s Restore, stopping the target need not stop its wanted helper. The package vector can match while the path restore replaces the helper’s working directory. This is a **restore over the wrong state**. It requires only an older ledger entry, even if the recovery itself uses the fixed wrapper. Require positive evidence that a submitted action used the closure-settlement semantics before treating success as settled. Where an earlier successful action lacks that evidence, establish quiescence independently or bar the mutation. Exercise recovery from a serialized pre-change success with a live helper. `crates/ud-root/src/service.rs:847` and `:865` at `e964238`, `crates/ud-root-proto/src/reply.rs:1258`, `crates/ud-exec/src/run.rs:5073`, `:5083`
>
> 2. **High — the guarded upgrade/install path can still reload after package drift. Related to P331-2’s sweep.** `install_verb` compares the vector without holding the frontend lock. Both signed simulations can agree, then a cooperating updater can change a covered package and its unit file while the desk downloads or checks the archive. The stale unit view sends `with_reload` directly to `daemon-reload`. The manager loads the changed definitions before the second planning pass or the package hook can refuse. Reinstating the reverted installed-state check at the start would leave this window open. For a guarded request, acquire the frontend lock and revalidate the full vector immediately before a planning reload, retaining the lock through the reload. Exercise drift **after** the signed simulation and assert that the manager was never reloaded. This is a separate wrong-host-change path on upgrade/install. The reported nonempty-Restore path passes. `crates/ud-root/src/step.rs:343`, `:346`, `:349`, `:423`, `:426`, `:696`, `:701`
>
> 3. **Medium — a durable write can outlast the 180-second submission deadline. Repeats P331-5 and P330-3.** On a fresh 900-second request, let judgment succeed at second 175 and the provisional write return at second 185. The 300-second action, 120-second settle interval and 30-second margin still fit, so the post-write check permits submission. The earlier deadline, measured from the first judgment, expired at second 180. The added test exercises only the case where the request reserve expires first. Carry the absolute deadline calculated in `judged` through the write and check that same instant at submission. Add a case where the retry window expires while the request reserve still fits. `crates/ud-root/src/service.rs:398`, `:425`, `:861`, `:874`, `:886`, `crates/ud-root/tests/root_ns.rs:22558`
>
> 4. **High — startup can terminate an unrelated process. P331-6 / P330-9.** Two services sharing a UID and PID namespace can have different state directories mounted at the same pathname. A legitimate master in the other mount namespace satisfies the textual `ControlPath` comparison, so this desk sends it `SIGKILL`. Even in one namespace, the matched process can exit between the command-line read and the signal, and its numeric PID can be reassigned to another process of the same user. The later death check cannot undo that signal. Use a verified desk-owned launch identity and a stable process handle for both signalling and exit verification, or an equivalently isolated containment group. A pidfd alone addresses PID reuse but does not establish ownership of the original candidate. `crates/ud-adapters/src/transport/ssh.rs:454`, `:457`, `:464`, `:468`, `:475`
>
> 5. **Medium — startup can admit SSH work while an opening master survives. Repeats P331-6 and P330-9.** For example, the same state directory can be bind-mounted under a different pathname at restart. The old master’s argv names the original path, so the scan skips it. If authentication is still pending, the shared directory has no socket to probe. Startup succeeds, and the orphan can publish its socket afterwards. There is also a fail-open evidence path: process enumeration and command-line read errors are skipped, and *any* error reading `stat` counts as death. Establish recoverable ownership before a child can connect, account for every outstanding launch at startup, and require affirmative exit evidence before admitting SSH work. Exercise restart while authentication is **still paused**. In the reported VM sequence, sshd resumed and the socket appeared **before** the next desk started. `crates/ud-adapters/src/transport/ssh.rs:450`, `:457`, `:464`, `:475`, `:507`, `:724`, `docs/reviews/astra-p331.md:233`
>
> **Containment ruling.** P331-6 does not meet the event-based bound. The first-start fix correctly handles an absent socket directory, and the VM run demonstrates cleanup of a visible orphan. Neither establishes launch ownership, namespace identity or verified death for every earlier master. `PR_SET_PDEATHSIG` is optional. A safe implementation that establishes those properties from launch through restart can meet the ruling.
>
> **Batch 3 ruling.** Hold intermediate-build acceptance. The blockers are the legacy-success recovery path, the guarded upgrade/install reload window, the lost 180-second deadline, and the two SSH containment failures. P331-1 goes to the owner under the final-attempt rule. P331-5 and P331-6 go to escalation. P331-3, P331-4 and the Batch 6 rulings retain their recorded dispositions.

---

## Part 2 — Responses

- **Finding 1 (P331-1)** gets the owner's fix (`resolver-p333.md`, Part 3).
  **Finding 2** is on its first attempt. **Finding 3 (P331-5)** gets the
  cheap fix; if that doesn't pass, it is deferred until before the first
  release (P334). **Findings 4 and 5 (P331-6)** are deferred until before
  Stage 2's incident logins are enabled (P334). They are not touched here.

### Implementer's responses (Opus 5.5, 2026-11-21)

One commit on top of `212ad4a`, `8624a26`. Batch 4 stays stashed.

**1. (High, critical; the owner's fix) A legacy success.**
- A unit action counts as settled only if it finished, its request
  ended, and its outcome is complete **and** either changed nothing or
  recorded its walked units (`!changed || !job_units.is_empty()`).
- A changed success from an older wrapper has no `job_units`. It now
  falls into the existing *units not recorded* bar, so nothing that
  changes the host is sent: Accept only, in effect.
- **Test:** `a_legacy_success_without_recorded_units_is_not_settled`
  (desk). A restart answers with the older shape (`complete`, `changed`,
  no `job_units`), the unit then fails, and the manager still has a job
  on a helper:
  - the run ends *failed, not restored*, saying the units are not
    recorded;
  - after the restart, no stop, start, `restore apt` or `restore path`
    is sent.
- **`Outcome::valid` is not tightened.** Treating a changed service
  outcome with no `job_units` as invalid would turn such a row into an
  unreadable result for every caller of the reply check, and break the
  test builders, without closing any further path. The desk's rule
  above already bars the row.
- **VM** (`legacy.sh`):
  - The update's restart row was rewritten to the older shape: its 150
    recorded units removed. The ledger's update guard was dropped for
    the rewrite and then put back.
  - `udpi-helper.service`'s start job was running, and the row read *Not
    working*.
  - The owner's Restore from the row was refused: *the units an earlier
    action on udpi-demo-a.service (restart-1) could reach are not
    recorded, so whether their jobs ended cannot be established*.
  - Nothing was sent, and `udpi-demo-a` stayed at 1.1-1.

**2. (High, first attempt) The guarded upgrade and install reload.**
- A guarded `apt-upgrade` or `apt-install` (a non-empty comparison
  vector) never reloads for its planning before a locked comparison.
  When its unit check finds a view stale, it:
  - takes dpkg's frontend lock;
  - checks the whole vector again under it. A difference is
    `host_changed`, naming the package, and the log reads *the host is
    not in the state the desk expects: no reload, nothing installed*;
  - only then reloads, still under the lock;
  - releases the lock and plans again. That pass compares the signed
    set again before its own unit check.
- An unguarded request (an empty vector) keeps the plain reload.
- **The sweep:** the live check after a package step can also reload.
  For a guarded request, it now runs under the frontend lock taken
  again, and after a step that succeeded, only once the post-check holds
  again under that lock. That covers guarded upgrades and installs; the
  restore had its lock already (P331-2).
- **Test:** `a_guarded_upgrade_reloads_only_after_a_locked_comparison`
  (namespace). A helper's view is stale, and another package manager
  moves the covered package while apt downloads, after the signed
  simulation:
  - the result is `host_changed` (`demo-svc`), with zero reloads and no
    dpkg run;
  - with nothing moved, the one reload runs and the upgrade goes on.
  - The move changes the database `dpkg-query` lists in full, which the
    vector reads. The fixture's per-package status, which the unit check
    reads first, does not change. So the test stands for a move after
    that read.
- **Not tested:** the two new `finish` branches (the lock not taken, and
  the post-check differing before the live check) have no test of their
  own.
- **VM** (`drift.sh`). An actor waited for the `udpi-demo-b` upgrade
  request's own `downloading` line, after its signed simulations. It
  paused that request's wrapper, and once apt's download had ended it
  ran `dpkg -i udpi-demo-b_1.1-1` and edited the unit file
  (`NeedDaemonReload=yes`). Then it let the wrapper go on:
  - the upgrade was refused `installed_mismatch` at its unit check.
    That check reads each effect's installed version before any unit
    view, so it caught the move first;
  - the run ended *not started*, and the desk installed nothing;
  - systemd logged **no reload** after the wrapper went on. Its one
    *Reloading…* came during the actor's own `dpkg -i`, while the
    wrapper was paused.
  - **This is not evidence for the fix.** The earlier installed-state
    check stopped the drift, and the build before `8624a26` would give
    the same result. The new locked branch was not reached on the VM.
  - That branch covers a move after that read, and a covered package
    outside the effect set. No current VM card covers such a package
    (a card's coverage is its planned effects), so that case was not
    run. The namespace test exercises the branch.
  - The first try is kept in the log. Its actor fired on the pre-start
    plan's `downloading` line, and its own `dpkg -i` then held the lock:
    *not started: the pre-start plan did not finish: refused:
    apt_locked*. That systemd reload came from the actor's `dpkg -i`
    too.

**3. (Medium, the cheap fix) The deadline at submission.**
- `judged` now returns its own absolute deadline: the earlier of the
  180 s retry window and the request's end less the reserve. The check
  after the durable write refuses submission once that instant has
  passed, as well as when the request's reserve no longer fits.
- In either case nothing is submitted, the outcome is unchanged, and
  `unit_query_failed` is recorded (also in `retries`).
- **Test:** `a_write_past_the_retry_window_submits_nothing` (namespace,
  test-only hook `/hook/retry-window`, which is in the release check's
  forbidden list). The window runs out during a stalled write, while
  the request still has room for the action. Nothing is submitted, and
  the log reads *the judgement's time ran out*.
- **VM:** not run. The case needs the test-only hooks, which the release
  binaries refuse, and a real write that stalls for seconds can't be set
  up on the VM. The namespace test covers it.
- **`SETTLE`'s comment** now reads: the bound on a unit action's job
  wait after its client returned (failed, timed out or succeeded).

**Behaviour changes, disclosed:**
- A changed unit-action success with no recorded units bars every later
  change on its run (Accept only).
- A guarded upgrade or install with a stale unit view holds dpkg's
  frontend lock through a vector comparison and its one planning reload.
- Its live check runs under the frontend lock taken again, which is
  not waited for. After a package step that succeeded, the outcome keeps
  its change. But it ends refused, with no live check:
  - `apt_locked` if another process holds the lock at that moment;
  - `host_changed` if the host moved since the post-check.

**Checks** (`8624a26`):
- fmt clean, and clippy (`-D warnings`) clean;
- workspace tests: 162 results, 2805 passed, 0 failed, 24 ignored, with
  the four `SKIPPED` lines;
- the release check: `scripts/release-check.sh` runs `cargo` on the
  host it is started on, so its exact `cargo test` invocation ran through
  the build wrapper instead. Both of the script's conditions hold: *==
  both releases passed their checks*, and *1 passed; 0 failed*. The
  script's own *release-check: ok* line was not printed.

**VM:** three sessions on test VM 1, each rolled back before and after. The
VM is stopped at the end. The logs begin with the commit and the
binaries' SHA-256.
- **The first session** (the legacy and drift cases): legacy passed, and
  the drift actor fired early, as above.
- **The second** (the same cases again): legacy passed again, and the
  drift is as reported above.
- **The third:** A6 (*failed, restored*, `udpi-demo-b` updated) and A7
  (*failed, not restored* with the kept file changed, then the owner's
  Restore *restored*) passed as before.
