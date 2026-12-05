# GPT-6.2 Astra review P347: the P346 fix round (not confirmed; findings 2 and 3 partial)

- **Review:** GPT-6.2 Astra, round P347 (2026-11-23), a confirmation round in
  its own checkout of HEAD `287407d`: fix attempt 1 for each P346 finding
  (`280a525..287407d`, see P346 Part 2). Written by Opus 5.5 through helper
  sessions. Code read only.
- **Verdict:** not confirmed. Batch 5 is still held.
  - **Closed:** P346 findings 1 and 4 to 8.
  - **Partial, with three blockers:**
    - finding 2: a failed machine-id probe keeps the old positive
      identity;
    - finding 3: npm's candidate bin table can name the wrong command;
    - finding 3: the owner's Restore still applies a pre-fix whole-bin
      backup.
- **Also before Batch 5 is accepted:**
  - the candidate lookup isolated from project npm configuration;
  - PLAN's Restore-class and retry descriptions corrected.
- **Gates kept:** all P345 and P346 gates stand. A4, A16 and per-link Restore
  need a distinct disposable target before the first real-server account
  update.

---

## Part 1 — Review text (P347)

> ## P347 verdict
>
> **Not confirmed for the Batch 5 intermediate build.** Six P346 findings are closed. Findings 2 and 3 are partial. A failed machine-ID probe can leave an account runnable on stale evidence. npm can also record the wrong bin names for a valid candidate, and owner Restore can still replace an entire bin directory from an older backup.
>
> I reviewed `280a525..287407d` in commit order. This was a read-only code and test review. I changed no files, made no commits, and did not compile Rust. The workspace, Clippy, release, without-fix, and disposable-VM results below are implementer-reported. File references are relative to `update-desk/`.
>
> ## P346 findings
>
> | P346 | Status | Evidence and regression coverage |
> |---|---|---|
> | 1. npm rejects duplicate config paths | **Closed** | `crates/ud-exec/src/driver.rs:834` gives the install distinct empty user and global config files and preserves npm’s exit status. `crates/ud-exec/tests/run_user.rs:3934` checks the command. Real npm 9.2.0 reportedly installed the exact target and reached the registry for the missing-version failure. In the complete driver, a missing version now normally stops at the earlier manifest lookup. `crates/ud-exec/tests/run_user.rs:4306` pins that outcome. |
> | 2. Desk-machine exclusion | **Partial** | The row, transactional click, Update, and owner Restore all apply the three-way decision. See `crates/ud-core/src/update_row.rs:649`, `crates/ud-store/src/clicks.rs:558`, and `crates/ud-exec/src/run.rs:4180` and `:5774`. The regressions are `crates/ud-core/tests/update_row.rs:768`, `crates/ud-store/tests/clicks.rs:1254`, and `crates/ud-exec/tests/run_user.rs:3719` and `:3782`. They cover equal, absent, and different IDs. They miss the transition from a different ID to a failed probe. `crates/ud-store/src/host_lock.rs:406` retains the old positive evidence. |
> | 3. Restore affects unrelated bin entries | **Partial** | New backups form the union of installed and candidate names at `crates/ud-exec/src/run.rs:4417`. `crates/ud-exec/tests/run_user.rs:4196` checks both automatic and owner Restore, including prior absence, an unrelated changed link, and a link added later. The fixture supplies an unambiguous `npm view` response and creates a new-format backup. Neither the lossy candidate response nor a pre-fix whole-directory backup is covered. |
> | 4. Tracked account service fails HTTP verification | **Closed** | `crates/ud-exec/src/run.rs:4325` obtains the tracked account’s checked login, and `:6826` uses it to establish listener ownership. `crates/ud-exec/tests/run.rs:8021` covers healthy and wrong-listener cases. The reported A40 VM rerun also distinguished them when the HTTP endpoint returned success in both cases. |
> | 5. Identity refusal and origin-read precedence | **Closed** | `crates/ud-adapters/src/checker.rs:2575` gates the origin read on successful identity checking. `crates/ud-core/src/update_row.rs:557` surfaces the refusal ahead of command approval. `crates/ud-adapters/tests/checker_acquire.rs:3534` inspects the actual transport arguments for the shared-UID and permitted cases. The row regression is at `crates/ud-core/tests/update_row.rs:768`. |
> | 6. Registry parsing and credential handling | **Closed** | `crates/ud-core/src/npm_origin.rs:40` parses and validates the URL. `crates/ud-adapters/src/checker.rs:1627` returns a generic error for an invalid value and falls back only for an unset scope. `crates/ud-core/tests/npm_origin.rs:4` covers URL handling, and `crates/ud-adapters/tests/checker_acquire.rs:3489` covers scoped fallback. |
> | 7. Writes from the two remaining `npm ls` reads | **Closed for Batch 5** | The installed reader and discovery listing use the shared no-write arguments at `crates/ud-core/src/templates.rs:1775` and `crates/ud-adapters/src/discovery.rs:24`. `crates/ud-adapters/tests/local.rs:991` exercises the installed reader with a write-sensitive fake and checks the listing’s arguments. The Batch 6 system-context refusal remains a separate gate. |
> | 8. PLAN wording about admission facts | **Closed** | `docs/PLAN.md:16672` now distinguishes execution authorization from the separation display. The display still consumes `Admission::of_fact` at `crates/ud-adapters/src/capability.rs:904`. This was a documentation correction, so there is no new runtime regression test. |
>
> ## Designer’s calls
>
> 1. **Re-read the machine decision.** Agreed. The click cannot grant an enduring exemption from a machine-safety check. All four enforcement points are present. Their answer is only as current as the stored host observation, which is the remaining blocker.
> 2. **Remove the desk-UID rule until Part 3.** Agreed for a host established to be a different machine. Equal numeric UIDs on different machines do not by themselves identify the desk process’s account. The remote root, control, Pi, and UID-collision checks remain at `crates/ud-core/src/identity.rs:94`. Repair the machine evidence and retain the local UID requirement for Part 3.
> 3. **Read candidate bins before install.** The early *not started* outcome on E404 is correct. The view uses the exact spec, frozen registry argument, cleared environment, distinct configs, disabled logs and notifier, and a disposable cache. It writes temporary files and removes them on normal exit. One configuration distinction matters: the SSH transport starts in `/`, and the view lacks the install’s `--global`, so npm can still load project configuration there. Isolate project configuration too and test effective registry selection for a scoped package. The output parser also needs the blocking repair below. `crates/ud-adapters/src/transport/ssh.rs:45`, `crates/ud-exec/src/driver.rs:826`.
> 4. **Root reads account-supplied bin names.** The component validator excludes traversal, separators, hidden names, and option-like names. Descriptor-relative traversal, no-follow opens, metadata checks, and reading a final symlink as a link provide the symlink and race protection. The root reader can inspect a bounded directory or regular file at the named location as well, so “only reads links” overstates the restriction. I found no path escape introduced by this change. `crates/ud-root-proto/src/kinds.rs:40`, `crates/ud-root/src/rootread.rs:603` and `:630`.
> 5. **Reconstruct the confirmation class on owner Restore.** Consistent with decisions 49 and 50 in this code. Recovery loads the original click, resolves its specific enrolment revision, and reconstructs the class from that capability and the clicked network-storage setting. Losing a working wrapper afterwards cannot turn a required read into account-only success. Correct the contrary claim in PLAN and pin this with an owner-Restore test that changes the current capability after backup. `crates/ud-exec/src/dispatch.rs:292` and `:497`, `crates/ud-exec/src/run.rs:2118` and `:5748`, `docs/DESIGN.md:15971`.
>
> ## Blocking findings and expected fixes
>
> 1. **Stale machine identity can authorize account work.** A host previously recorded as different can be re-enrolled or reprobed with no readable machine ID. The store refreshes the record timestamp while retaining the old hash. Each enforcement point can consequently return *different*, including when the replacement endpoint is the desk. Distinguish a key-only observation from an attempted machine-ID read that failed. Retain historical identity for lock and quarantine reconciliation if needed, but make current account eligibility *unknown* until a successful probe binds it to the current enrolment. Add a different → unreadable → different regression through click and execution, including owner Restore. `crates/ud-web/src/routes/monitoring.rs:1246`, `crates/ud-store/src/host_lock.rs:403` and `:900`.
>
> 2. **The candidate response can name the wrong command.** For a package whose sole bin key is `name`, npm can format the bin table as a string. The parser interprets every string bin as the package basename. When those names differ, the backup can omit the link the install actually creates and include an unrelated link. Restore can then report success with the new command still present. Empty stdout is also accepted as positive evidence of zero links. Read an unambiguous machine representation of the exact candidate, or refuse when the shape is ambiguous or missing. Pin the real npm output for this case and verify the resulting Restore path set. `crates/ud-core/src/npm_bins.rs:29` and `:61`, `crates/ud-core/tests/npm_bins.rs:39`.
>
> 3. **Owner Restore still applies legacy whole-bin backups.** Recovery extracts individual bin names from the covered set for root confirmation. The restore helper independently iterates **every path in the kept manifest**. For a pre-fix manifest containing `<prefix>/bin`, it can replace that directory, remove an unrelated newer command, and omit the replaced directory from root confirmation. Validate the manifest’s complete mutation set before any host change. Refuse a legacy implicit whole-bin backup when its safe per-link scope cannot be established, and use the same validated set for Restore and confirmation. Add an old-format fixture with an unrelated link created after backup. `crates/ud-exec/src/run.rs:5748`, `crates/ud-exec/src/run.rs:4573`, `crates/ud-exec/src/account_copy.rs:1133`, `crates/ud-exec/src/run.rs:2247`.
>
> ## Implementer’s open points
>
> - **Unreadable later machine ID — blocking.** This is the remaining production failure in finding 2.
> - **Set-aside entry after an unconfirmed restore — note.** The refusal is conditional. When the recorded sibling identity matches and the destination already matches the kept copy, retry skips the rename and can retry confirmation. A changed destination or conflicting sibling correctly requires inspection. Keep both branches in the recovery tests and describe the condition precisely. `crates/ud-exec/src/account_copy.rs:1138`.
> - **Two ignored web tests without machine IDs — note.** Supply explicit different-machine evidence when porting or re-enabling these tests, so they reach the account-helper behavior they are intended to exercise. `crates/ud-web/tests/pi_dispatch.rs:2339` and `:2437`.
> - **A4, A16, and per-link Restore on a second machine — gate.** The same-machine refusal and A40 results are valid evidence for their respective cases. A successful account update and Restore still require a distinct disposable target. Gate the first real-server account update on that run, within the owner-authorized test scope.
>
> ## Milestone gates
>
> **Before accepting Batch 5**, close the three blockers, demonstrate scoped candidate lookup against the approved registry despite conflicting project configuration, and correct PLAN’s Restore-class and retry descriptions. The reported A40 VM run satisfies P346’s tracked-service rerun.
>
> **The remaining P346 gates stand.** Before Batch 6 exposes approval, complete the per-account helper, system-context reader refusal, and normal-route coverage for approval binding, withdrawal, and stale revisions. Before the first real-server account update, pass A4 and A16 with a default `0700` home, actual owner approval, a real transient-user-unit npm install, independent version verification, and Restore preserving unrelated bin entries. Owner authorization remains required.
>
> **All P345 gates stand.** B and the remaining clock or timing cases precede the first real-server system-package update. C precedes the first real-server rollout. Both D paths precede Stage 2 incident logins. The Compose 2.35.0 minimum and forward-clock container case precede the first real-server container enrolment.

---

## Part 2 — Fix attempt 2

These are the second fix attempts for P346 findings 2 and 3, plus the other
items P347 gated, authored by Opus 5.5. Each new safety test failed once
with its fix disabled.

- **Stale machine identity (finding 2):** `729f6fa`, with migration 0053.
  Two events leave the recorded id not current: a probe that tried and
  failed to read the machine id, and a new host key recorded without a
  read. Until a later probe reads the id, the row, the click, Update and the
  owner's Restore all see *unknown*. The historical id stays for the lock's
  duplicate rule. Tests cover different → unreadable → read → new key →
  read through the click, and Update and the owner's Restore across an
  unreadable probe.
- **npm candidate bin names (finding 3):** `9bc752a`.
  - When npm prints `bin` as text, the desk reads it again by key.
  - Empty, foreign or ambiguous output refuses the backup.
  - Real npm 9.2.0 on the test VM printed a one-key `name` table as text.
    The second read gave the right link name, which the install then
    created.
- **Legacy whole-bin backups (finding 3):** `9bc752a`. Before anything is
  put back, the kept manifest's paths must equal the item's paths, which are
  also the set root confirms. A pre-fix backup holding the whole bin
  directory is refused, with no host change.
- **Project configuration in the candidate lookup:** `9bc752a`.
  - The view and the install run with `--global` from a private directory,
    and a scoped package's frozen registry is passed explicitly.
  - On the test VM, a conflicting root `.npmrc` did not change the
    registry the desk used.
- **PLAN corrections and pinning tests:** `312545d`, `68f9043` and `2c463c2`.
  - The owner's Restore rebuilds its confirmation class from the click's
    own enrolment revision, with a test.
  - The set-aside retry is conditional, with a test of both branches.
  - The two ignored web tests now record a different machine.

Checks at `9bc752a`, the binary the test VM ran:

- full workspace: 166 results, 2929 passed, 0 failed, 24 ignored, 4 skipped;
- clippy `-D warnings` clean;
- `release-check: ok`.

The test VM ran the real-npm harness, A40 healthy and with the port held by
another process, A4, A11 and A17. Each ended as expected, and nothing ran as
an account.
