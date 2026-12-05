# GPT-6.2 Astra review P363: the archive's architecture and the preflight's answer closed; template units partial

- **Review:** GPT-6.2 Astra, round P363 (2026-12-01), in its own checkout of
  HEAD `5a40327`. A confirmation round over `05de827c..5a40327`: the kept
  archive's architecture and the preflight's answer at attempt 2, the
  checker's template units, before the whole VM acceptance is repeated. The
  code was written by Opus 5.5. Code read only; the checks, the without-fix
  runs, the binary hashes and the VM results are as the implementer reported
  them.
- **Verdict:** both attempt-2 findings are closed. The template units are
  partial: the checker can lose a loaded instance between its enumeration
  and its read. A comparison of co-installed instances can refuse a correct
  tracked-item run. The credited run waits for both.

## Part 1 — Review text (P363)

> **P363 verdict at `5a40327`. Both attempt-2 findings close. Hold the credited VM acceptance on `3e9af2b`.** The archive fix establishes the earlier installed architecture through backup, dispatch and Restore. Both row types now require a typed restart judgment for the requested unit. The template change has a separate admission defect. Acquisition can enumerate a loaded instance and then discard it before reading its properties. Step 7 can accept the card with that instance missing. Fix the loss, confirm the checker regression, then run the whole VM acceptance once on the resulting build.
>
> Source references below are relative to `update-desk/`.
>
> | Item | Ruling |
> |---|---|
> | 1. Archive architecture | **Closed, attempt 2.** Legacy package archives with missing architecture cannot support automatic package Restore. Fresh archives retain their identity through all three Restore completion paths. A separate multiarch comparison can falsely refuse a tracked-item run, as detailed under item 7. |
> | 2. `restart-check` answer | **Closed, attempt 2.** A missing, mismatched or refused answer stops either row before upgrade. Explicit `unknown` and `absent` retain their intended meaning. |
> | 3. Template units | **Partial.** The normal small-set case works for concrete names, aliases and non-service types. The full set of instances found is not guaranteed to reach judgment. This is a demonstrated checker admission error by source inspection. I found no corresponding bypass of the wrapper or the owner’s Update authorization. |
> | 4. Designer’s calls | **Accept** the legacy refusal, fresh-click rule, dedicated refusal code, single package observation, scope of the expected architecture and distinction between the two mismatch outcomes. Accept an empty template expansion only when enumeration and reading establish that it is empty. |
> | 5. Coordinator’s proposals | **Confirm all four with qualifications below.** The database-package refusal applies to the whole system plan. The stock fixture cleanup gates the first public push. The row wording is first-release Copy. Acceptance of `93ba5f0`’s inferred manifests depends on that build’s reported disposable-only use. |
> | 6. Preflight | **Accept the proposed split between VM and test evidence.** No need to induce a false trusted-wrapper answer or bypass an earlier production refusal to obtain VM credit for an inner guard. The preflight sessions remain uncredited. |
> | 7. Regressions and gates | **Open** on template instance coverage before the credited run. The trigger comparison also has a false-refusal case on a tracked item on a multiarch host. It does not undermine archive identity or block a native-only target. |
>
> ### Archive and Restore
>
> `Architecture` now comes from the same dpkg row as status and version. Backup takes the unique on-disk instance, excludes residual configuration-only records from that choice, preserves *absent* where appropriate, and refuses ambiguity. `apt-keep` also takes the architecture from its classifying read. The report carries the architecture, the stored covered set preserves it, and extension and reconciliation check an existing recorded value. The desk adds it to the comparison vector at the backed-up version, and the signer checks that field against the covered set. A package moving to its update candidate need not retain its old architecture. `crates/ud-root/src/apt.rs:397,453`, `crates/ud-root/src/backup.rs:301,745,1061`, `crates/ud-root/src/store.rs:459`, `crates/ud-adapters/src/root.rs:615,631,718,2204`, `crates/ud-exec/src/run.rs:524,724`, `crates/ud-root/src/verify.rs:145,181`.
>
> A `backup apt` extension checks every manifest archive lacking an architecture. An apt Restore opens and verifies the kept files before either empty branch or a real transaction. Neither operation fills a missing field from the current host. On normal dispatch, even when every effect name was previously covered, an installed effect without recorded architecture is requested from `backup apt` again. The refusal prevents the upgrade. At the desk, the owner’s Restore offer, submission, an already-admitted recovery and the run’s own Restore have checks before a service stop. `crates/ud-root/src/backup.rs:1026,1061,1556,1563`, `crates/ud-adapters/src/root.rs:742,1545`, `crates/ud-exec/src/run.rs:2168,5307,6487`, `crates/ud-store/src/recovery.rs:191,503,829,890`.
>
> A real Restore checks the manifest’s architecture after configuration and triggers while holding the frontend lock. A signed empty Restore does the same under the lock before planning. A plan that turns out empty reacquires the lock and checks again. In a mixed plan, a same-version package of the wrong architecture refuses before another package is restored. The named regressions cover the legacy `all` archive after upgrade and after manual installation, both empty paths, the mixed plan, wrong final architecture after a real Restore, the comparison phases and the completely covered dispatch for both rows. `crates/ud-root/src/step.rs:1843,2020,2079,2150,2177`, `crates/ud-root/tests/root_ns.rs:23837,23928,23969,24017,24053,24138,24192`, `crates/ud-exec/tests/run.rs:3711`.
>
> **Manual recovery is conditional.** The displayed directory agrees with the wrapper’s directory construction. `dpkg-deb --field` identifies the kept file, and apt can install an explicitly selected local archive. The missing fact is still the architecture required by the earlier installation. An owner needs independent evidence for that choice and should review apt’s proposed transaction before accepting it. If the owner cannot establish the earlier identity, these steps cannot confirm recovery. Installing archives alone also does not undo every possible new package or path change. Make that limit explicit in the recovery copy. The reported successful manual leg establishes the procedure for its known package. `crates/ud-store/src/recovery.rs:589`, `crates/ud-root/src/backup.rs:349`, `docs/PLAN.md:20794`.
>
> ### Restart judgment and template coverage
>
> The driver now requires a completed response containing a `RestartJudgment` whose `unit` equals the unit requested. Protocol validation requires a refusal payload exactly for a refused verdict. A status response, ordinary restart outcome or another unit’s judgment therefore cannot advance either driver. The tests exercise both kinds of row and assert that no upgrade, restart or Restore follows the bad answers. The actual restart retains its independent admission check. `crates/ud-exec/src/driver.rs:400,417,602,781`, `crates/ud-root-proto/src/service.rs:108`, `crates/ud-exec/tests/run.rs:3612,3648`.
>
> **The template defect occurs at the 128-unit batch boundary, below the documented 512-unit limit.** For example, a package can extend a timer template with 129 loaded instances. `loaded_instances` can discover all 129. The full-property reader then calls `queue.drain(..).filter(...).take(128)`. Dropping that drain removes the unread tail. With no dependency leading back to the last timer, its properties are never read. The remaining queue can be empty and the read marked complete. The core reconstructs the template’s subjects from the facts that survived. A `FailureAction=reboot` on that final timer can therefore disappear from step 7. A timer is sufficient for this case because service membership does not independently add it back. The old checker’s bare-template query failed on the reported systemd version, so this change can turn a monitor-only result into an incorrect acceptance. `crates/ud-adapters/src/checker.rs:2512,2554,2586,2591,2630,2867`, `crates/ud-core/src/checker.rs:51,3287,4740,4821`.
>
> Preserve the enumerated roots until each has a corresponding full-property read. If the closure exceeds the evidence limit, return unavailable. Checking `UnitFacts.complete` alone would miss the dropped tail, since that flag can already be true. Also bind alias discovery to a usable identity response. The parser currently ignores `Id` and substitutes the requested name when `Names` is missing. That fallback cannot establish that an alias-only match was absent. Add acquisition-to-verdict regressions with the unsafe timer in a second batch, an over-limit set, and an incomplete identity response for an alias-only match. Existing tests establish the small-set, malformed-list and no-instance cases. `crates/ud-adapters/src/checker.rs:2142,2183,2554`, `crates/ud-adapters/tests/checker_acquire.rs:561,639`, `crates/ud-core/tests/checker.rs:1239`.
>
> The wrapper retains its independent package-file and live checks. Its live expansion enumerates the affected types, reads names, applies the drop-in rules and has its own bound and refusal path. An incorrect card does not grant permission to reboot or establish that a reboot occurred. It does defeat the checker’s promised monitor-only decision. I found no changed interpretation of a concrete unit on the ordinary no-template acquisition path. `crates/ud-root/src/units/show.rs:455,485,531`, `crates/ud-root/src/step.rs:332`.
>
> ### Remaining rulings and evidence
>
> 1. **MariaDB and Valkey.** Where either candidate produces the recorded `unit_link_unsupported`, the combined system plan refuses the whole selection before package installation, removal or service restart. Refresh, downloads and a possible planning reload can precede refusal, so “nothing on the host changed” is too broad. On a target with either package, exercise inclusion on its copy. Explicit exclusion is usable only if the remaining plan can leave the package alone. A target that needs the affected database updated waits for supported handling and service verification. Otherwise first release is appropriate. The two specific package outcomes are implementer-reported. `crates/ud-exec/src/driver.rs:363,498,541,602`, `crates/ud-root/src/step.rs:332,421,644`, `docs/PLAN.md:20754`.
> 2. **Fixture serial.** The closure fixture was changed. The generated stock corpus still contains the disposable-image serial. Its bytes participate in fixture and generator integrity checks, but the serial is not an update decision input. Regenerate with short serials masked and verify the material actually being published, including any history included in the first public push. `crates/ud-root-proto/fixtures/debian13-stock/common/stock-units.txt:182`, `scripts/gen-profile-fixtures.py:521,564`, `crates/ud-root-proto/src/fixtures.rs:431,564`.
> 3. **Plan-refusal wording.** First-release Copy. The reason shown on the row obscures the wrapper’s refusal. The refusal itself remains effective. `docs/PLAN.md:20765`, `crates/ud-exec/src/driver.rs:373`.
> 4. **Inferred legacy architecture.** Accept on the reported deployment history. A populated field from `93ba5f0` does not distinguish direct observation from the old inference. Disposable-only use is the basis for excluding those manifests from the first real server. `docs/PLAN.md:20768`, `docs/reviews/astra-p362.md`, Part 1.
> 5. **Checkpoint and trigger comparison.** Exact snapshot equality across the lock handoff is appropriate. The per-dpkg comparison has a different requirement. `by_package` sorts entire status records, including mutable status and trigger fields before architecture. `db_change` compares the resulting ordered `(version, architecture)` vectors. Two installed instances at the same version can change order when just one acquires an allowed awaited trigger. For example, initially settled `amd64` and `i386` entries sort in that order. If the latter becomes `iW `, it sorts first even though both architectures and versions are unchanged. This can falsely report `apt_transaction_mismatch` after package work. Pair records by stable instance identity before comparing the allowed transitions. The system row already excludes such hosts. Tracked apt items have no equivalent host-wide guard. Treat this as a multiarch compatibility regression and require resolution before relying on that tracked-item case. I found no false Restore confirmation from it. `crates/ud-root/src/apt.rs:346`, `crates/ud-root/src/step.rs:1015,1099,1114,1204,1309`, `docs/DESIGN.md:9856`.
> 6. **Evidence boundary.** Accept test-only coverage for the wrapper’s inner `architecture_unrecorded` and `restore_unverified` outcomes, legacy fully covered dispatch, and malformed or mismatched preflight replies. Those tests exercise paths that a correctly functioning outer layer can prevent a VM from reaching. The reported Restore legs, the 373-package run, and SSH and chrony restarts remain preflight observations. Git confirms that only DESIGN and PLAN changed after `3e9af2b`. The clean checks, **3,013 passed, zero failed, 137 ignored and four skipped**, without-fix failures, builds, binary comparisons, hashes and all VM outcomes are implementer-reported. I inspected source and history read-only, ran no tests or builds, and contacted no host. `docs/PLAN.md:20771,20781,20804`.
>
> ### Milestones at `5a40327`
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | Existing credit remains on `93ba5f0` within its recorded scope. **Hold the new credited run.** Confirm complete template evidence, identify the replacement staged binaries by hash, then run the whole acceptance once. |
> | Representative test-machine acceptance | Wait for that build’s complete VM acceptance and the owner’s go-ahead. Exercise the actual target’s origins, exclusions and required service coverage. |
> | First real-server account update / rollout | C remains closed. Report applicable evidence and obtain explicit owner approval. Legacy Pi-per-user installations still require supported recovery, withdrawal of old wrapper trust on other hosts and re-enrolment without database editing. |
> | First real-server system-package update | **Blocked.** Complete the representative test machine, including its selected packages, usable origins, required services and Restore. Preserve corrected A40, follower waits, B and closing inventory. Report the build and results and obtain explicit owner approval. |
> | First Stage 2 incident login | Resolve both D paths covering failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle Compose 2.35.0 minimum-version presentation and the forward-clock case. Retain the backward-clock last-look test gap. C1 used 2.35.1. |
> | First public push and first release | Mask the remaining stock-fixture serial before public push. Carry P353(a/b), restart/follower timing, reads across withdrawal, legacy trust and recovery presentation, Decision 57 executor retirement with reachable coverage, and the signed container pre-start read for the release enabling Update. Retain P360/P361 reader and Copy deferrals, linked-keyring and ambiguous-origin support where needed, the two database-package limits, the refusal wording and the ordinary release checklist. Both P358 Copy findings remain closed. |

## Part 2 — Coordinator's rulings

- **The archive's architecture** and **`restart-check`'s answer:** closed on
  attempt 2.
- **Template units:** attempt 2, as *Restart judgment and template coverage*
  states it: no enumerated unit is lost before its full read, a closure over
  the limit is unavailable, and alias discovery needs a usable identity
  response. With the three acquisition-to-verdict regressions named.
- **The comparison of co-installed instances** (*Remaining rulings* 5): fixed
  in the same round, though a native-only target does not need it. It is in
  the code this round changed.
- **The manual recovery's limits** (*Archive and Restore*): stated on the page
  in the same round, as it is this round's own text.
- **MariaDB and Valkey, the row's refusal wording, the inferred manifests:**
  as Astra rules. The stock fixture's serial and the history that held the
  closure fixture's are settled before the first public push.
- **Order:** Astra confirms the fixes' code, then the whole VM acceptance
  runs once, on that build.
- **Gates:** as Astra's milestone table.
