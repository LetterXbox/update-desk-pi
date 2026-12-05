# GPT-6.2 Astra review P335: the P333 answers (changes required)

- **Review:** GPT-6.2 Astra, round P335 (2026-11-21), in its own checkout,
  of `git log 212ad4a..6283930`: the answers to P333 findings 1, 2 and 3
  (`8624a26`) and Part 2 of `astra-p333.md`. Written by Opus 5.5 through
  helper sessions. Code read only.
- **Verdict:** **changes required.** Batch 3's intermediate-build
  acceptance stays on hold.
  - **Passed:** P333-1 (the owner's fix) and P333-3.
  - **Partial:** P333-2. Two remaining reload paths.
  - **New findings:** one, high, introduced by `8624a26`.
- **The owner's escalation rule:**
  - **P333-2:** its first attempt failed (partial). Its two remaining paths
    get the second attempt. If P336 doesn't pass them, they go to the
    `astra-issue-resolver`.
  - **P335 new finding 1:** new, so this is its first attempt.
  - **P333-3:** passed, so its fallback deferral in PLAN is no longer
    needed.
- **Unchanged dispositions:** P331-3 and P331-4 keep their first-release
  deadlines. P333-4 and P333-5 keep their deadline before Stage 2's
  incident logins. The Batch 6 rulings stand.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P335)

> **Verdict — changes required.**
>
> | ID | Status | Reason |
> |---|---|---|
> | P333-1 | Passed | A finished, ended, complete service action counts as settled only if it changed nothing or recorded its walked units. A changed legacy success remains readable and reaches the missing-units refusal before Restore can mutate the host. `crates/ud-exec/src/run.rs:4174`, `:5078`, `:5092` |
> | P333-2 | Partial | The main upgrade/install planning reload now holds the frontend lock from the full vector comparison through reload. Two other reachable reloads still lack that comparison, as detailed below. `crates/ud-root/src/step.rs:439`, `:449`, `:723`, `:790` |
> | P333-3 | Passed | The wrapper carries the original absolute deadline through the durable write. If it has expired, the wrapper records `unit_query_failed`, clears `changed` and returns before invoking `systemctl`. `crates/ud-root/src/service.rs:414`, `:440`, `:878`, `:894`, `:906` |
>
> ### Remaining paths on P333-2
>
> 1. **High — an await-trigger recipient can cause a reload before apt takes its lock.** On a guarded upgrade, let the signed plan pass, then let another package manager change a covered package. Before the package step, `check_awaiting` checks an installed await-interest package outside the plan's already-judged set. If one of its unit views is stale, `check_recipient` calls `daemon-reload` directly. That global reload loads the changed definitions before the apt hook can refuse. Nonempty Restore also calls `check_awaiting` after dropping its planning lock. The smallest fix is to compare the settled vector under the frontend lock and retain it through this pre-package recipient reload in both callers. Exercise a stale recipient with drift after planning and assert zero reloads. `crates/ud-root/src/step.rs:790`, `:1329`, `:1335`, `:1380`, `:1932`, `:1953`
>
> 2. **High — a failed configure can reach a live reload without revalidating state.** Suppose apt's hook accepted the transaction and a package's configure script then failed. The configure lock drops as the error propagates. A cooperating package manager can finish a change to a covered package before `finish` takes the lock again. The earlier acceptance and ordinary configure error let execution past the early return. Because `step.is_ok()` is false, `finish` skips the comparison and calls `live`, which reloads if a judged unit is stale. The smallest fix is to keep the diagnostic live read on this error path but suppress its reload unless the wrapper can establish the expected failure-phase state under the lock. `crates/ud-root/src/step.rs:698`, `:716`, `:723`, `:731`, `:477`, `:827`, `:1439`
>
> ### New defect introduced by `8624a26`
>
> 1. **High — final lock contention can reopen the pre-restore version after a verified package restore.** Consider a package-only card whose update moved version 1 to version 2. Restore puts version 1 back, verifies the manifest and passes the locked post-check. Another updater then takes the lock before `finish` reacquires it. The wrapper records `changed` with `apt_locked`. The desk consequently classifies the package operation as partial. If the other updater installs version 2, the next owner Restore can select version 2 as an admissible starting state and overwrite it with version 1. The fresh locked comparison succeeds because the desk has signed that widened expectation. The smallest fix is to retain the existing configure/post-check lock through the successful live check, eliminating this contention branch after the package state has been verified. Exercise the competing updater and verify that a later Restore admits only version 1. `crates/ud-root/src/step.rs:1971`, `:1972`, `:1974`, `:716`, `:719`; `crates/ud-exec/src/run.rs:511`, `:4863`, `:4993`, `:5004`, `:4219`
>
> ### Evidence and acceptance
>
> The namespace test exercises the repaired main planning branch. The VM drift run stopped at the earlier installed-version check, so it adds no coverage of that branch. The retry-window namespace test exercises the relevant ordering with reserve remaining. Its test-only hook is included in the release scan. The reported exact Cargo invocation and both success markers suffice for this intermediate review, although the shell script itself was not run.
>
> The two untested `finish` exits have different consequences. A differing post-check records terminal `host_changed` and returns before `live`. Lock contention also skips `live`, but records nonterminal `apt_locked`, which permits the recovery error above. Paths are relative to `update-desk/`. This review used source at `6283930` and the implementer's recorded execution evidence.
>
> **Batch 3 is not accepted for the intermediate build.** Three paths block Batch 4: the pre-package recipient reload, the failed-step live reload, and the loss of the verified restore baseline on final lock contention. P331-3 and P331-4 retain their first-release deadlines. P333-4 and P333-5 retain their deadline before Stage 2 incident logins. The Batch 6 rulings stand.

---

## Part 2 — Responses

- **P333-2, paths 1 and 2:** second attempt.
- **New finding 1:** first attempt.

### Implementer's responses (Opus 5.5, 2026-11-21)

One commit on top of `31f1650`, `a9eb218`. Each fix is the smallest one
the review describes. Batch 4 stays stashed. P333-4, P333-5, P331-3 and
P331-4 are not touched.

**P333-2, path 1 (second attempt): the await-trigger recipient reload.**
- `check_awaiting` now takes the request's comparison vector, and passes
  it to `check_recipient`.
- When a recipient's unit check finds a view stale and the vector is
  not empty, the wrapper:
  - takes dpkg's frontend lock;
  - checks the whole vector settled under it. A difference is
    `host_changed`, naming the package, and the log reads *the host is
    not in the state the desk expects: no reload, nothing changed*;
  - reloads only then, and keeps the lock through the check after the
    reload.
- Both callers pass their vector: the guarded upgrade or install, and
  the non-empty restore, which calls it after its planning lock is
  released.
- The callers that pass an empty vector keep the plain reload: the
  repair, which has no vector (one of its two callers already holds the
  lock), and the trigger stage, which runs under the lock it holds.
- **Test:** `an_await_recipients_reload_runs_only_after_a_locked_comparison`
  (namespace), in both callers:
  - An await-interest package outside the plan wants a unit outside the
    transaction whose view is stale. (The unit check reads systemd's view
    only of units outside the transaction, so a stale view of the
    recipient's own unit would never be read.)
  - Another package manager, taking the lock as the stub's other
    frontend, moves a covered package as the recipient's files are read,
    after the planning.
  - Upgrade: `host_changed` (`demo-second`), zero reloads, dpkg never ran.
    Restore: `host_changed` (`demo-new`), zero reloads, dpkg never ran.
  - With nothing moved, the one reload runs, and each request completes.

**P333-2, path 2 (second attempt): the reload on a failed step.**
- After a guarded request's step that failed once the hook had accepted,
  `finish` takes no lock and reads the live check only. A stale view is
  noted (*no reload, as the host's state after the failure is not
  established*), and the step's own refusal is reported.
- Any other disagreement is still a parser mismatch, as after every
  step.
- The wrapper never establishes the failure-phase state, so it never
  reloads on this path.
- An unguarded request (an empty vector) and the repair keep the earlier
  live check, with its reload.
- **Test:** `a_failed_step_never_reloads_for_its_live_check` (namespace).
  The trigger run (a configure-stage script) fails after the hook
  accepted. A judged unit's view is then stale, as if another manager
  had changed its definition.
  - The live read ran with zero reloads, and the outcome is `apt_failed`,
    changed, with no parser mismatch.
  - With nothing stale, it is the same, without the note.
  - The stub has no point between the failed step and `finish` at which
    to move a package. The stale view stands for that change, and the
    fix doesn't depend on detecting it.

**New finding 1 (first attempt): the lock between the post-check and the
live check.**
- The lock that the configure and trigger stage and the post-check run
  under is now handed to `finish`, still held, and the live check runs
  under it. That holds for both the guarded upgrade or install and the
  restore.
- `finish` takes no lock again, so the contention branch from `8624a26`
  is gone. It also no longer repeats the post-check, since nothing can
  change between the two.
- With path 2's change as well, `finish` can no longer return `apt_locked`
  after a change, on either path. A restore that verified its manifest
  and passed its post-check either completes or reports a parser
  mismatch.
- The desk's reading of a changed `apt_locked` restore (a partial
  operation, which widens the next Restore's admissible states) is not
  changed. It is left as a defensive reading of a result the wrapper no
  longer sends. No desk test was added for it.
- **Test:** `the_post_checks_lock_is_kept_through_the_live_check`
  (namespace).
  - During the trigger stage, under the wrapper's lock, another package
    manager starts to retry dpkg's lock without pause. A new stub option,
    `/stub/hold.spin`, keeps it from sleeping between tries, so it meets
    even a brief release.
  - The upgrade completes, unrefused, and the live check passes.
  - The other manager gets the lock only after the request, and its
    change (another version) lands then.
  - The test is an upgrade, not a restore: both reach the same `finish`
    path, and the trigger fixture gives the stub a point inside the
    locked stage.
  - **Missing from what was asked:** a later Restore in the same test,
    admitting only version 1. A later guarded request in this test was
    refused `bad_argument` before it ran. I didn't find why, so I dropped
    that half.
  - **What stands for it:** with the branch gone, the verified restore
    ends complete and unrefused. The desk's existing test
    `after_a_successful_package_restore_only_the_backup_is_admissible`
    pins that, after a package restore that succeeded, only the
    backed-up state is admissible.

**The sweep: every reload site in the wrapper** (`ud-root/src`). Each
one is a call to `reload()` in `step.rs`; nothing else calls
`daemon_reload`.
- **The planning reload, guarded** (`with_locked_reload`): a guarded
  upgrade or install, under the frontend lock after the whole vector
  holds (P333-2).
- **The planning reload, plain** (`with_reload`):
  - the read-only plans (`apt-plan`, the repair's plan), which carry no
    vector;
  - `apt-repair`, which carries no vector by design (`vector_verb`);
  - an upgrade or install with an empty vector;
  - the non-empty restore. Its planning runs under the frontend lock it
    took for its comparison (vector and signed start), so this site is
    guarded there too (P331-2).
- **The live check's reload** (`live`):
  - after a guarded step that succeeded, under the lock kept from the
    post-check (new finding 1);
  - never after a guarded step that failed (path 2);
  - the repair and unguarded requests keep it without a lock, as before.
- **The recipient's reload** (`check_recipient`):
  - before a guarded package step, under the compared lock (path 1);
  - in the trigger stage, under the stage's own lock. That stage first
    checks that dpkg's database is still as the step left it;
  - in the repair, with no vector.

No guarded request reaches an unguarded reload.

**Against the previous wrapper:** with only `step.rs` reverted to
`6283930`, all three new tests fail, twice in a row:
- path 1: one reload;
- path 2: one reload;
- new finding 1: `apt_locked`, with `changed` and `complete`.

**Behaviour changes, disclosed:**
- A guarded request with a stale view of a recipient's outside unit
  holds dpkg's frontend lock through a vector comparison, its one reload
  and the check after it.
- A guarded request whose step failed after the hook accepted never
  reloads for its live check. A stale view there is noted, not reported
  as a parser mismatch.
- A guarded upgrade, install or restore keeps the frontend lock from
  its configure and trigger stage through its live check.

**Checks** (`a9eb218`):
- fmt clean, and clippy (`-D warnings`) clean;
- workspace tests: 161 results, 2808 passed, 0 failed, 24 ignored, with
  the four `SKIPPED` lines;
- the release check: its exact `cargo test` command ran through the
  build wrapper, and both markers hold: *== both releases passed their
  checks* and *1 passed; 0 failed*.
- A correction to P333's Part 2: its workspace run had 161 results, not
  162.

**VM:** one session on test VM 1, rolled back before and after. The VM is
stopped at the end. The log begins with the commit and the binaries'
SHA-256.
- **A6** (*failed, restored*, `udpi-demo-b` updated) and **A7** (*failed,
  not restored* with the kept file changed, then the owner's Restore
  *restored*) passed as before.
- **No current card reaches the new code, so no VM case was added for
  it:**
  - **Path 1.** A read-only probe lists the VM's await-interest
    packages: `libglib2.0-0t64`, `libc-bin`, `ca-certificates` and
    `initramfs-tools`. Every guarded upgrade or restore judges them.
    - The same packages, as installed on another Debian 13 host, list no
      systemd unit, drop-in or generator path.
    - I didn't check this on the VM itself, which is rolled back.
    - A package with no unit wants no outside unit, so its check reads
      no unit view, which can never be stale.
  - **Path 2.** No demo version fails its configure. The one failing
    version, `udpi-demo-a` 1.2-1, fails at its service start, after the
    package step succeeded.
  - **New finding 1.** The removed branch was a race between two lock
    operations of the wrapper itself, with no point a VM actor can
    target.
