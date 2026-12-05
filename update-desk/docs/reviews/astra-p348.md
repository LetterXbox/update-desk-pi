# GPT-6.2 Astra review P348: fix attempt 2 for P346 findings 2 and 3 (not confirmed; to escalation)

- **Review:** GPT-6.2 Astra, round P348 (2026-11-24), a confirmation round in
  its own checkout of HEAD `fee2f90`: fix attempt 2 for P346 findings 2 and 3,
  and the items P347 gated (`d334921..fee2f90`, see P347 Part 2). Written by
  Opus 5.5 through helper sessions. Code read only.
- **Verdict:** not confirmed. Batch 5 is still held. P346 findings 2 and 3
  are still partial after two fix attempts, so they go to escalation under
  the owner's rule of 2026-11-21. Four blockers remain:
  1. migration 0053 marks every historical machine id current;
  2. a later probe error discards a failed machine-id read, and a key change
     made through enrolment does not invalidate the id;
  3. npm's text form of a `bin` table can still hide a link name the desk
     does not query;
  4. Restore stops a service before it refuses a mismatched manifest.
- **Low, before Batch 6 exposes approval:** the npm private directory is not
  removed on a setup failure.
- **Closed:** the PLAN corrections and the ignored web tests' fixture.
- **Gates kept:** all P345, P346 and P347 gates stand.

---

## Part 1 — Review text (P348)

> **P348 verdict — not confirmed.** Keep Batch 5 on hold. Fix attempt 2 closes the reported cases for a completed machine-ID probe, npm 9.2.0’s one-key `name` bin table, and an owner Restore that would rename a legacy bin directory. Three blockers remain. Schema 0053 can promote stale identity evidence, the candidate lookup can still omit a real bin link, and Restore can stop a service before refusing its backup.
>
> I reviewed `d334921..fee2f90` read-only. File references are relative to `update-desk/`.
>
> | Item | Status | Evidence and regression coverage |
> |---|---|---|
> | 1. Current machine identity | **Partial** | `crates/ud-store/src/host_lock.rs:436` invalidates a completed failed read and a changed key recorded without a read. The historical hash remains available for duplicate detection. The row, click and execution read the shared decision at `crates/ud-web/src/view_updates.rs:143`, `crates/ud-store/src/clicks.rs:558` and `crates/ud-exec/src/run.rs:4061`. `crates/ud-store/tests/clicks.rs:1379` pins the failed-read and key-change transitions. `crates/ud-exec/tests/run_user.rs:4363` covers Update and owner Restore. Neither covers promotion of an old hash during migration or a machine-ID read followed by an error elsewhere in the probe. |
> | 2. Candidate bin names | **Partial** | `crates/ud-core/src/npm_bins.rs:98` distinguishes the returned `bin.name`, `bin.email` and `bin.url` fields from the package’s top-level `name`. A genuine `email` or `url` bin key is therefore read correctly when returned. `crates/ud-core/tests/npm_bins.rs:45` covers `name`, `name` with `email`, and the name-only fallback. `crates/ud-exec/tests/run_user.rs:4512` checks the kept paths. The reported npm 9.2.0 install confirms the sole-`name` case. The three queried keys do not exhaust the tables that other host npm versions format as text. |
> | 3. Legacy whole-bin backups | **Partial** | The comparison at `crates/ud-exec/src/run.rs:4585` uses exact path strings. `outermost` sorts and removes covered descendants on the item side at `:774`. Manifest validation requires sorted, unique, grammar-valid, non-overlapping paths at `crates/ud-xfer/src/proto.rs:673` and `crates/ud-root-proto/src/reply.rs:821`. Thus set equality cannot conceal a duplicate in an accepted manifest. It runs before the transfer helper mutates files on both Restore paths. `crates/ud-exec/tests/run_user.rs:4454` checks that no rename is sent and a later unrelated link survives. It does not check service actions, which can precede the comparison. |
> | 4. Project configuration | **Partial** | Registry isolation is closed. `crates/ud-exec/src/driver.rs:828` and `:838` pass the scoped override as one quoted argument, use global mode in a fresh private directory, select distinct user and global configs, and clear the inherited npm environment. `crates/ud-exec/tests/run_user.rs:4598` exercises both commands from a conflicting project. The reported real-npm run also selected the approved registry for view and install. Cleanup covers ordinary npm success and failure, but misses earlier shell exits. |
> | 5. PLAN corrections | **Closed** | `docs/PLAN.md:16983` correctly binds the Restore class to the click’s enrolment. `crates/ud-exec/tests/run_user.rs:4547` removes the wrapper from the current enrolment, resolves the click’s original capability, and checks that Restore still requires root confirmation. `docs/PLAN.md:17058` states the conditional set-aside retry. `crates/ud-exec/tests/run_user.rs:4670` verifies that an unchanged destination can complete confirmation and a changed one refuses with `replaced_entry`. |
> | 6. Ignored web tests | **Closed** | The shared fixture records an explicit different-machine hash at `crates/ud-web/tests/pi_dispatch.rs:2263`. Both cases use that setup and retain their existing ignore annotations at `:2342` and `:2440`. This closes the fixture note. Neither case counts as passing runtime coverage. |
>
> ### Findings and expected fixes
>
> 1. **Blocking — migration assigns freshness that the old store could not establish.** `crates/ud-store/src/migrations/0053_machine_id_current.sql:10` marks every non-null historical ID current. A schema-52 host last read as *different*, then reprobed unsuccessfully, has exactly the same stored hash as a host whose latest read succeeded. After upgrade, `crates/ud-store/src/host_lock.rs:947` returns that hash to all four enforcement points. Preserve it for the lock and initialize legacy account eligibility to *unknown*. Add a schema-52 upgrade regression that refuses click and execution until a fresh successful read.
>
> 2. **Blocking — a later probe error can discard the failed identity observation.** At `crates/ud-adapters/src/capability.rs:508`, an unreadable machine ID becomes `None`. The subsequent clock read at `:519` can fail the entire probe. The recheck then exits at `crates/ud-web/src/routes/monitoring.rs:1226`, before recording *unknown* at `:1247`. The old *different* decision survives. Also, enrolment can update a shared destination’s recorded key at `:902` through `crates/ud-store/src/auth.rs:490`, which updates only `host_keys`. The designer’s rule is sound if every published key change and attempted ID read participates in it. Bind freshness to the enrolled fingerprint and preserve invalidation on failed or refused probe publication, guarded against a superseding enrolment. Pin the failed-ID-then-failed-clock sequence and key propagation to another existing record.
>
> 3. **Blocking — npm’s display formatter can hide an unqueried bin name.** The host npm is not pinned to 9.2.0. In npm 11.19.1, `cleanup` in `lib/commands/view.js:450` also formats a small object containing `name` and `trustedPublisher` as a person string. Both are valid bin names with string targets. The desk’s second read at `crates/ud-exec/src/run.rs:4470` queries only `name`, `email` and `url` beneath `bin`. It therefore keeps `name` and omits `trustedPublisher`. Refusing only the zero-key case would still miss this example. A package-basename fallback is justified when the underlying manifest establishes a scalar `bin`; two formatted projections alone do not establish that. Read a representation that preserves the raw `bin` type and all keys, or refuse ambiguous text. Pin the two-link case through backup and Restore. Also reject unexpected second-response fields and value types; `crates/ud-core/src/npm_bins.rs:101` currently accepts any matching-name object and ignores the values.
>
> 4. **Blocking — Restore validates the manifest after service mutation.** The common Restore path sends `restore-stop` at `crates/ud-exec/src/run.rs:4686`, calls `desk_restore` at `:4747`, and can send `restore-start` at `:4807` even after the path comparison refuses. An owner restoring a legacy npm backup with a health unit can interrupt a running service despite the promise of no host change. Validate the digest and complete path set before the first service action, then use that validated manifest for transfer and confirmation. Extend the regression to assert zero stop, start, stage and rename requests for a refused manifest on both Restore paths.
>
> 5. **Low — private-directory cleanup misses setup failures.** At `crates/ud-exec/src/driver.rs:828` and `:843`, `cd "$d" || exit 1` bypasses cleanup after `mktemp` succeeds. A fatal config-file redirection or catchable termination can also skip the trailing `rm`. Install cleanup immediately after directory creation, preserve the command status, and cover a setup failure and an npm failure. This is separate from registry selection.
>
> ### Gates
>
> - **Before Batch 5 acceptance**, close findings 1–4 and pin the failed transitions. P346 findings 2 and 3 remain partial after their second fix attempt. The prior closures of P346 findings 1 and 4–8 stand. The reported A40 healthy and wrong-listener results satisfy the tracked-service rerun.
> - **Before Batch 6 exposes approval**, close the cleanup finding, complete the per-account helper and system-context reader refusal, and verify approval binding, withdrawal and stale revisions through the normal click.
> - **Before the first real-server account update**, retain the P346 and P347 gate. Pass A4, A16 and per-link Restore on a distinct disposable target with a default `0700` home, actual owner approval, a real transient-user-unit npm install, independent version verification and preservation of unrelated links.
> - **All P345 gates stand.** B and the remaining timing cases precede the first real-server system-package update. C precedes the first real-server rollout. Both D paths precede Stage 2 incident logins. The Compose 2.35.0 minimum and forward-clock container case precede the first real-server container enrolment.
>
> I changed no files, made no commits and did not compile Rust. The workspace, Clippy, release, without-fix and VM results are implementer-reported at `9bc752a`. The later retry test at `2c463c2` was reviewed in source.

---

## Part 2 — Escalation

P346 findings 2 and 3 were still partial after two fix attempts, so they went
to the resolver: Claude Fable 5.2 and Gemini 4 Carbon, judging
independently. Both judges rated both issues not critical, for every
sub-path, and GPT-6.2 Astra confirmed this in round P349. The full record is
`resolver-p346-2-3.md`.

- **Deferred:** every escalated path, this round's finding 5, and the two
  further checks from P349, all to close before Batch 6 exposes the origin
  or command approval (PLAN Task 33 item 6).
- **Batch 5:** accepted for the intermediate build.
- **Gates kept:**
  - the disposable-target run of A4, A16 and per-link Restore before the
    first real-server account update;
  - all P345 gates.
