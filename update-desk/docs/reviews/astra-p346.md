# GPT-6.2 Astra review P346: Batch 5, account npm and 15.2.4 (not confirmed; four blocking findings)

- **Review:** GPT-6.2 Astra, round P346 (2026-11-23), in its own checkout of
  HEAD `27193ed`: Batch 5 of PLAN Task 33 (account npm and DESIGN 15.2.4),
  the range `ad32a0d..27193ed`, with DESIGN `ef7d281` and `29e18dc`.
  Written by Opus 5.5 through helper sessions. Code read only, plus one
  read-only npm startup check.
- **Verdict:** not confirmed. Batch 5 is held for four blocking findings:
  1. the npm install's two config arguments, which real npm rejects at
     startup;
  2. the desk-machine exclusion, which a desk enrolled through SSH, or one
     with an unreadable machine identity, passes;
  3. npm Restore of the whole `<prefix>/bin`, which can undo an unrelated
     package's links;
  4. system verification of a tracked account service with an HTTP check,
     which always records listener ownership as unavailable.
- **Should-fix before Batch 6 exposes approval:**
  - identity-refusal precedence and the skipped origin read;
  - registry URL parsing and credential handling;
  - the no-write flags for the two remaining `npm ls` paths.
- **Note:** PLAN's wire-facts wording.
- **Gates kept:** all P345 gates stand.

---

## Part 1 — Review text (P346)

> **P346 verdict: not confirmed.** The account npm driver builds a command that real npm rejects before it contacts a registry. I also found gaps in the desk-machine exclusion, npm Restore coverage, and system verification of tracked account services. The Batch 5 refusal cases can stand as evidence for those specific paths. A4 and A16 remain open end to end.
>
> ### Findings
>
> | Severity | Location within `update-desk/` | Failure scenario and expected fix |
> |---|---|---|
> | **Blocking** | `crates/ud-exec/src/driver.rs:828`, `crates/ud-exec/tests/run_user.rs:3903` | The install passes `/dev/null` as both `userconfig` and `globalconfig`. I checked those arguments with a read-only `npm config get` on npm 11.19.1. It exited during startup with `double-loading config "/dev/null" as "global", previously loaded as "user"`. The driver test explicitly asserts this argument pair and simulates a successful install. Use two distinct, trusted empty config sources. Exercise the production arguments with the supported VM npm, including a successful install and a missing-version failure that actually reaches the frozen registry. |
> | **Blocking** | `crates/ud-core/src/update_row.rs:713`, `crates/ud-exec/src/run.rs:4076`, `crates/ud-store/src/host_lock.rs:433` | A desk enrolled through SSH passes the row’s `Destination::Local` check. Even when the machine IDs match, execution excludes only the desk process’s uid. Another ordinary account on that same machine can pass. An unreadable or absent machine ID also produces `false`, allowing the desk-uid check to be skipped. DESIGN 15.2.4 excludes **all** account methods on the desk machine until Part 3. Carry a same/different/unknown machine decision into the row and click, and enforce it again on Update and Restore. Test SSH to the desk with a different uid and with missing identity evidence. |
> | **Blocking** | `crates/ud-exec/src/run.rs:758`, `docs/DESIGN.md:13690` | Restoring the entire `<prefix>/bin` can undo another package’s bin change made after the backup. A delayed owner Restore can therefore remove a working command unrelated to the clicked package. Keep the package directory and the old and candidate bin entries affected by this install, recording prior absence where needed. Test that Restore repairs the selected package’s links and preserves an unrelated link added after backup. The final implementation has **no lock-record backup**, consistent with the amended origin design. |
> | **Blocking** | `crates/ud-exec/src/run.rs:6579`, `crates/ud-exec/src/run.rs:6707` | A system click tracking an account service with both `unit` and `http` reads the user unit’s state but never populates the system-service `report`. The HTTP branch then records listener ownership as unavailable every time, even for a healthy service returning the expected status. This affects system Update and Restore verification in the current build. Read listener ownership through the tracked account’s checked login, as the account-item verifier does at `crates/ud-exec/src/run.rs:3474`. Cover a healthy service and a port held by another service. |
> | **Should-fix** | `crates/ud-adapters/src/checker.rs:2567`, `crates/ud-core/src/update_row.rs:555` | A rejected identity still triggers an npm configuration read through that login. Separately, a card with a command health check can return the step-8 approval message before reaching the npm identity refusal. Skip the origin read after an identity refusal and give a known identity refusal precedence over approval wording. Test a shared uid together with a command health check and assert that no origin read is sent. |
> | **Should-fix** | `crates/ud-core/src/npm_origin.rs:30`, `crates/ud-core/src/npm_origin.rs:46`, `crates/ud-adapters/src/checker.rs:1628` | The registry parser accepts raw printable HTTP-prefixed text, including userinfo and query strings, and interpolates it into stored checker evidence and row wording. It also collapses an invalid explicit scoped registry and an unset scope into the same fallback. Parse a supported registry URL, reject credential-bearing or malformed values without echoing them, and fall back only for an unset scope. Test both rejection and fallback before origin approval ships. |
> | **Should-fix** | `crates/ud-core/src/templates.rs:1759`, `crates/ud-adapters/src/discovery.rs:68`, `docs/DESIGN.md:18837` | Both remaining `npm ls` paths can leave control-account logs or update stamps. Apply the no-write flags to any retained permitted invocation and test its home-directory effects. Batch 6 must also enforce the designed refusal of these program reads in system context. The flags alone do not satisfy that contract. |
> | **Note** | `docs/PLAN.md:16669`, `crates/ud-adapters/src/capability.rs:904` | PLAN says the desk no longer reads the wrapper’s wire facts. `Admission::of_fact` still consumes them for the separation display. Amend PLAN to say that admission facts no longer authorize execution. |
>
> ### Judgments requested
>
> 1. **Designer’s calls.** Checking identity at acquisition and execution is sound, subject to the machine-identity finding above. The wider *Account evidence* label is conservative. Ruling (i) is sound for newly acquired readings: current producers supply no policy revision, and the retained storage code can still read historical classifications. The four deleted classification tests exercised the retired opt-in. A public-registry target and an exact install from an owner-approved registry are compatible if an unavailable target fails and restores. Seeding the approved origin is appropriate for driver isolation; it supplies no evidence for the owner approval flow or real npm startup.
> 2. **Wire facts.** The literal PLAN claim is inaccurate. The separation display still consumes admission facts. I found no remaining use of those facts to grant update permission.
> 3. **Shared uid and `None`.** On an otherwise eligible npm row, `Some(Err)` wins over an approved or unresolved origin, and the serde-defaulted `None` yields Re-check. Root npm remains unavailable. Pip, brew, archive, self-update, script and container cannot reach Update through this branch. A command-health approval message can still mask the identity reason earlier in row evaluation. `crates/ud-core/src/checker.rs:527`, `crates/ud-core/src/update_row.rs:625`, `crates/ud-core/src/update_row.rs:729`.
> 4. **npm reads.** The new flags address the observed origin-read writes. Control-account writes from the other two invocations should also be eliminated. The Batch 6 system-context refusal remains necessary.
> 5. **A4 on a 0700 home.** Entry refusal is correct for Batch 5. `checked_edit` records the failed check and returns its step and reason before saving a catalog revision. For a new card there is consequently no row to show, and a click naming that missing record correctly starts nothing. Keep this as a refusal capture and rerun A4 after the per-account helper and approval flow land. `crates/ud-web/src/routes/monitoring.rs:1649`.
> 6. **Migration and Restore.** I found no production SQL reading or writing the three retired tables after 0052. The schema-51 fixture exercises migration, old snapshot loading, retained reading classification and a new click. The shared account-specific Restore predicate is used by display and transactional acceptance. The broader claim that every caller uses `Store::restore_refusal` is imprecise: `take_over` repeats the terminal-evidence and covered-set checks before calling the shared predicate. `crates/ud-store/tests/clicks.rs:1187`, `crates/ud-store/src/recovery.rs:87`, `crates/ud-store/src/recovery.rs:163`, `crates/ud-store/src/recovery.rs:470`.
>
> ### Gates
>
> - **Before accepting Batch 5**, fix the four blocking findings and demonstrate their regression cases. The tracked-service HTTP case warrants a system-package VM rerun because it affects an already enabled path.
> - **Before Batch 6 exposes origin or command approval**, close identity-refusal precedence, registry parsing and credential handling. Complete the per-account helper and the system-context reader gate. Verify approval binding, withdrawal and stale revisions through the normal click path.
> - **Before the first real-server account update**, pass A4 and A16 on the disposable VM with a default 0700 home, an actual owner approval, a real npm install through the transient user unit, independent version verification, and Restore that preserves unrelated bin entries. Retain the existing owner authorization gate.
> - **P345 gates remain in force.** B and further clock or timing cases precede the first real-server system-package update. C precedes the first real-server rollout. Both D paths precede Stage 2 incident logins. The Compose 2.35.0 minimum and forward-clock container case precede the first real-server container enrolment.
>
> I reviewed through `27193ed`. The workspace, release and VM results are implementer-reported. My independent runtime check was limited to npm configuration startup. I changed no files, committed nothing and did not compile Rust.

---

## Part 2 — Fix attempt 1

Each finding below had its first fix attempt, authored by Opus 5.5. Each new
safety test failed once with its fix disabled.

- **Finding 1, the npm install's config arguments:** `3644668`. The install
  gives npm two distinct empty configuration files. The exact production
  command ran with real npm 9.2.0 on the test VM: an install, and a missing
  version refused by the registry.
- **Finding 2, the desk's own machine:** `6193ba4`, with DESIGN 15.2.4 and
  14.5 in `a8f304e`. A three-way machine decision (same, different,
  unknown) is made on the row, inside the click's transaction, and again
  before Update and Restore. Same or unknown refuses every account method.
- **Finding 3, npm Restore paths:** `28dad67` and `7c860e7`. The backup
  keeps the package directory and only the bin links named by the installed
  or candidate manifest, recording absent ones. The owner's Restore of an
  account item, which always ended *not restored*, is fixed in the same
  commit.
- **Finding 4, a tracked account service's listener:** `28dad67`. A system
  click reads it through the tracked account's checked login. A new test VM
  case covers a healthy service and a port held by another process.
- **Should-fix 5, identity precedence:** `393c7b7` and `4d9e377`.
- **Should-fix 6, registry parsing:** `655e58a`.
- **Should-fix 7, the remaining `npm ls` reads:** `663bc57`, with the fake
  host in the web tests corrected in `1edea9c`.
- **Note 8, PLAN's wording:** `a13def6`.
- **PLAN *As built (Batch 5)*:** `f0e5303`, `d3629a9` and `4bf7977`.

Checks at `d3629a9`, the binary the test VM ran unchanged:

- full workspace: 166 results, 2923 passed, 0 failed, 24 ignored, 4 skipped;
- clippy `-D warnings` clean;
- `release-check: ok`.

A4 and A16 end to end wait for Batch 6 and for a second machine, because
the test VM's desk runs on the host it manages.
