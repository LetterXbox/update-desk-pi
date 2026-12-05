# GPT-6.2 Astra review P337: Batch 4, the system packages row (changes required)

- **Review:** GPT-6.2 Astra, round P337 (2026-11-22), in its own checkout,
  of Batch 4 of DESIGN 15 Stage 1 (`382549a`, `388457d`, `cfecd77`,
  `9677e94`, `6cf2873`, `fca922d`, `31921c0`). Written by Opus 5.5 through
  helper sessions. Code read only.
- **Verdict:** **changes required.** Batch 4 is not accepted for the
  intermediate build.
  - **Findings:** thirteen, seven high and six medium.
  - **Designer's calls:** eight acceptable (some with incomplete
    implementations), one partly acceptable, two not acceptable.
- **The owner's escalation rule:** every finding is new, so this is the
  first attempt for each. A finding still open or partial after its second
  attempt goes to the `astra-issue-resolver`.
- **Unchanged dispositions:** P331-3 and P331-4 keep their first-release
  gate. P333-4 and P333-5 keep their gate before Stage 2's incident logins.
  The Batch 6 deferrals keep their recorded gates.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P337)

> **Verdict — changes required.**
>
> The owner’s click freezes S, X and the restart list. The production driver plans S, stops on a reported removal, holdback or dependency on X, backs up S before planning, and extends coverage before sending the upgrade. The removal diagnosis uses simulation only. `apt-upgrade-system` enters the same `install_verb` as the reviewed tracked upgrade, including its locked reloads, recipient checks and lock handoff through the live check. Persisted terminal refusals still bar Restore. The ordinary unchanged stop paths return before `keep_backup`.
>
> The main defects are in **what the desk authorizes, what it includes in the locked comparison, and what it accepts as verified**. The reported VM passes exercise the principal workflow, including quarantine and owner-started Restore. They do not cover the counterexamples below. I reviewed `31921c0` read-only and did not rerun builds, tests or host operations. File references are relative to `update-desk/`.
>
> ## Designer’s calls
>
> | Call | Ruling | Reason |
> |---|---|---|
> | Read the vector once per maintenance pass through the first tracked apt card | Not acceptable as a prerequisite | Reusing the maintenance lock is sound. An enrolled Debian host with no tracked apt card still requires its own row under the owner’s OS-packages decision. |
> | More than 64 pending means no vector, with a reason | Acceptable bound, incomplete implementation | Refusing the whole observation preserves the meaning of S and X. The failed observation must invalidate the prior offer and explain the refusal on the row. |
> | Probe up to eight selected packages to attribute an excluded dependency | Acceptable | The complete plan establishes the conflict before the probes. The collective wording is accurate when no individual cause is established. |
> | Check only tracked service units | Not acceptable | An active unit can fail its accepted HTTP or process check. DESIGN 15.2.6 requires every tracked item’s health checks to pass. |
> | Confirm Restore from the kept packages and tracked units, with no restart | Partly acceptable | Checking every kept package, including prior absence, is appropriate. No additional restart is required. Confirmation also needs the applicable frozen health checks. |
> | Unticking moves a package to X and recalculates restarts from the rendered catalog | Acceptable selection rule | The page lists units per package and the transaction rechecks the resulting restart list. The source of eligible tracked units needs correction. |
> | Offer *Upgrade without the held-back packages* only after a holdback, while those packages remain pending | Acceptable | This is a fresh owner click. A removal-only result grants no authority to remove anything. |
> | Hide Update during an unfinished run or after 24 hours | Acceptable | Both conditions justify withholding the control. A known unusable newer observation must also withdraw it. |
> | Report a moved X package as *changed since the click* | Acceptable, incompletely implemented | This gives the owner an accurate reason before a package change. An early blocked-plan return currently skips the comparison. |
> | Check every selected package at its frozen candidate | Acceptable | That is the target the owner approved, including selected packages omitted from an effect list. |
> | Keep the previous sample if a new one would start too near the deadline | Acceptable | This preserves the last completed evidence. The dpkg reads inside an admitted sample still need the verification deadline. |
>
> ## Findings
>
> 1. **High — the signer admits other package-changing verbs in a system run.** `crates/ud-adapters/src/root.rs:1363` and `:1396`. The strict S/X and candidate checks belong to the `AptUpgradeSystem` arm. The same system scope also qualifies for ordinary `AptUpgrade` and `AptInstall`. For example, the signing interface accepts an ordinary install request for an unrelated package once its effect is covered and the comparison vector supplied. Coverage proves recoverability, not owner selection. The production system driver uses the intended verb, but the independent signer boundary requested for this batch does not enforce it. **Smallest fix:** restrict a system scope to its actual operation set before the generic verb arms, keeping the desk’s required reads, backup and owner-recovery operations. Test the ordinary upgrade and install verbs against a system scope.
>
> 2. **High — tracked packages can be absent from every locked guard.** `crates/ud-exec/src/run.rs:4694` and `crates/ud-adapters/src/root.rs:2048`. Suppose a tracked unit belongs to a card naming `app` and `helper`. Only `app` is pending. The click lists the unit for restart, but the desk adds only X to the covered vector. If another package manager changes `helper` before the restart, the locked comparison can pass and the desk restarts the unit. The signer’s `all` predicate accepts an empty tracked part. **Smallest fix:** establish the expected state of every package belonging to a unit the click may operate, carry those expectations across guarded phases, and require the complete expected set at signing. Keep guard-only packages outside restore coverage.
>
> 3. **High — catalog membership alone confers tracked-unit eligibility.** `crates/ud-core/src/system.rs:329` and `crates/ud-store/src/clicks.rs:1108`. An out-of-scope card can still name a pending package and a service. The system row lists that service and the click freezes it for restart, although scheduled tracking explicitly filters by scope at `crates/ud-web/src/scheduled.rs:85`. The click transaction consults neither tracking scope nor checker acceptance when deriving these units. Also, `system.rs:346` drops later cards sharing a unit, so selecting a package unique to the discarded card can omit a required restart. **Smallest fix:** derive the list from in-scope, checker-accepted items for the relevant revision, use the same derivation for rendering and admission, and union package memberships for shared units.
>
> 4. **High — a broken application can be reported as updated or restored.** `crates/ud-exec/src/run.rs:5837` and `:5895`, `crates/ud-core/src/system.rs:340`. A service can remain active while its accepted HTTP check returns 503. A process-only card disappears from the frozen tracked list altogether. Both verification and Restore confirmation can pass, and the latter can release quarantine. The synthetic empty health section also makes `pre_backup_checks` return without recording the tracked checks at backup time (`crates/ud-exec/src/run.rs:2591`). **Smallest fix:** freeze the applicable tracked check specifications and reuse their deterministic readers before backup, after upgrade and after Restore. Preserve each check’s result or unavailability. Batch 6’s step-8 deferral does not defer run-time verification of already supported checks.
>
> 5. **High — “nothing was removed” is inferred from the plan, even when the desk observes a removal.** `crates/ud-core/src/system.rs:268` and `crates/ud-exec/src/run.rs:5649`. An unrelated installed package can disappear between the upgrade and verification. A clean audit and correct S/X versions pass. The desk marks the backup kept, then `finish` can report the outside-coverage disappearance as detail beside an `UPDATED` outcome. **Smallest fix:** compare reliable pre- and post-run installed inventories for removals before recording success or replacing the kept backup. A missing inventory leaves that post-check unverified. Report the observed removal without attributing it to the desk absent evidence.
>
> 6. **High — a real dpkg hold fails both full-row and excluded-row handling.** `crates/ud-root/src/step.rs:570`, `crates/ud-root/src/backup.rs:736`, `crates/ud-core/src/system.rs:285`. An installed package with a newer candidate and dpkg status `hi ` enters the vector. When selected, its pre-plan backup rejects it as `not_installed`, preventing *needs decision*. When excluded, the locked settled-state predicate accepts it, but the final check requires literal `install ok installed`, so an otherwise successful update can quarantine the host for leaving the held package exactly as requested. A9’s unsatisfiable dependency is a different case. **Smallest fix:** recognize an actual hold on selected packages as *needs decision* before attempting their backup. For X, verify the frozen version and a settled installed state while respecting the hold.
>
> 7. **High — eligible hosts can have no row, and a known oversized vector can leave an old row actionable.** `crates/ud-web/src/scheduled.rs:97`, `:302`, and `crates/ud-web/src/view_updates.rs:346`. A wrapper-enrolled Debian host with no in-scope apt card is never visited. Separately, if an earlier read saw five pending packages and a re-check sees 65, only a warning is logged. The five-package vector remains the latest stored observation and can still pass click admission for 24 hours. **Smallest fix:** schedule vector maintenance by eligible host, use a host-bound check scope, and persist the unusable observation and reason. Render that state and require the latest observation to be usable in the click transaction.
>
> 8. **Medium — multiarch can silently produce an incomplete vector.** `crates/ud-root/src/step.rs:572` and `crates/ud-root/src/apt.rs:1020`. Installed instances are collapsed by unqualified package name, and policy parsing discards architecture qualifiers. A host with native and foreign instances can therefore report no pending change for a name whose foreign instance has a newer candidate. **Smallest fix:** query policy using dpkg’s binary package identities. If the current signed grammar cannot represent a pending instance unambiguously, mark the whole vector unavailable with that reason.
>
> 9. **Medium — the saved system incident misstates recovery and omits the relevant evidence.** `crates/ud-exec/src/run.rs:6069`, `:6074` and `:6133`. In an A8-style failure the incident says `automatic_restore: true`, reads the post-update version of only the first synthetic package, and skips the journal because the synthetic card has no unit. The failed tracked unit is already known. **Smallest fix:** build the incident’s method, restore capability, before/target/after package evidence and journal requests from the frozen system click and recorded checks. Bound collection and mark unavailable parts explicitly.
>
> 10. **Medium — blocked-plan diagnosis can misclassify both host drift and apt errors.** `crates/ud-exec/src/driver.rs:453` and `crates/ud-root/src/step.rs:645`. If X has moved and S also has a holdback, the driver returns *needs decision* before reading X. Separately, if apt cannot read its package lists, failed singleton simulations in both modes are treated as proof that those packages are held back. **Smallest fix:** check X before returning a blocked verdict, and produce a holdback only from a solver result that establishes one. Preserve execution, read and parse failures as failed plans.
>
> 11. **Medium — failure to extend backup coverage can quarantine an unchanged host.** `crates/ud-exec/src/run.rs:1809` and `crates/ud-exec/src/driver.rs:576`. If saving a new dependency’s coverage fails before submission, `root_inner` returns `ToolAnswer::Refused`. The driver classifies that as a failed upgrade, runs post-checks against an upgrade never sent, and takes the capture-and-quarantine path. **Smallest fix:** distinguish a proven pre-dispatch refusal from an admitted or uncertain operation. End the former as not started or backup failed, retain the previous kept backup, and release the lock when the ledger establishes that nothing changed.
>
> 12. **Medium — dpkg post-check reads can overrun the verification window.** `crates/ud-exec/src/run.rs:5785` and `:4947`. The sample passes its deadline to host facts and service status, but its chunked `DebInstalled` requests use `None`. A slow first chunk can consume the remaining window, and a later chunk can still start. The final time check prevents a late pass but cannot bound the reads or preserve a timely diagnostic. **Smallest fix:** thread the sample deadline through the chunked reader and stop admitting chunks once it expires.
>
> 13. **Medium — a previously valid card ID can make an existing catalog unreadable.** `crates/ud-core/src/catalog.rs:956`. A pre-0050 catalog containing a card named `system-packages` now fails validation when loaded, including when opening its historical revision. Migration 0050 already distinguishes record and system items by `kind`, and system items have a separate item-key derivation. **Smallest fix:** distinguish the synthetic row by its typed identity and preserve parsing of existing card IDs. Cover loading a pre-0050 catalog with this name.
>
> **Batch 4 is not accepted for the intermediate build.** Findings 1–13 require correction and independent re-check before Batch 5 proceeds. The reported A5, A8, A9, A18, A19, A6 and A7 results remain evidence for the paths they exercised. P331-3 and P331-4 retain their first-release gate, P333-4 and P333-5 retain their Stage 2 incident-login gate, and the existing Batch 6 deferrals retain their recorded gates.

---

## Part 2 — Responses

- All thirteen findings: first attempt.

### Implementer's responses (Opus 5.5, 2026-11-22)

Five commits on top of `0cea6ca`: `f862866` (the wrapper), `28505cb` (the
signer), `e4386fd` (tracked items and the click), `cabcf38` (the run) and
`bbfbd62` (the daily pass and the row). Findings 5 and 7 follow the
coordinator's rulings and DESIGN 15.2.6 as `0cea6ca` states it. Migration
0050 is edited in place, as no released database has it. P331-3, P331-4,
P333-4, P333-5 and the Batch 6 deferrals are not touched.

**1. The signer's system scope.** A system run's scope signs only the
row's operations: `apt-refresh`, `apt-plan-system`, `apt-upgrade-system`,
`deb-installed`, the backup and keep verbs, `restore apt`, `host-facts`,
`journal-read`, `proc-read` and `service`. The check runs before any verb's
own arm. **Test:** `a_system_run_signs_only_its_frozen_selection` refuses
`apt-upgrade`, `apt-install` and `apt-plan` in a system scope.

**2. The guard's tracked part.**
- After the backup, the run reads every package of every unit it may
  restart, outside S and X, and records each expected state (a `guard`
  backup step). A package not in a settled state ends the run *not
  started*.
- Every guarded request carries that set as the comparison vector's
  tracked part, recovery included. Guard-only packages stay outside restore
  coverage.
- The signer requires exactly that set: one missing or one extra is
  refused.
- **Tests:** `a_restarted_units_other_packages_are_held_to_their_state` (a
  second package moved by another updater stops the restart and
  quarantines the host), and the signer test's missing and extra cases.

**3. Tracked-unit eligibility.**
- A tracked item is one record in the saved scope whose current card the
  checker accepted: its latest answer, for its current card, enrolment and
  host settings, is `accepted`. A `monitor_only` card is not tracked.
- Each item keeps its packages and its typed checks (service unit,
  process, http). The page, the route and the click transaction use one
  store derivation.
- Restart units are a union over items, so a unit two cards share keeps
  both cards' packages.
- **Tests:** `only_in_scope_cards_the_checker_accepted_are_tracked`
  (store), and the union and guard cases of the core restart-list test.

**4. Health checks.** One reader runs each tracked item's service,
process and http checks, failures and unavailable reads kept apart. It runs
before the backup, after the upgrade (each sample) and after Restore, and
each result is recorded in the run's steps. An http check's listener is
read from the unit's own status; a process read that finds nothing is a
failure. **Tests:** `a_tracked_items_http_check_fails_a_system_run`,
`a_process_only_tracked_item_is_checked_before_backup_and_after_the_upgrade`,
`a_system_restore_is_not_confirmed_while_a_tracked_check_fails`.

**5. Removals the desk observes.**
- **The read:** `deb-installed` with no package reads the whole installed
  set: every package dpkg records but the not-installed, in one
  `dpkg-query --show` of the database. It is whole or refused, never
  chunked. A name recorded twice refuses as `system_vector_multiarch`; a
  set past the bound as `installed_set_too_large`. The signer admits it
  only in a system run.
- **The bound:** the outcome's 512 KiB, unchanged. A Debian 13 host
  measured 67 bytes per package, so it holds about 7,700 packages, past a
  heavy desktop's 3,000 to 4,500. A count bound of 16,384 stands beside it.
  The size is checked before the outcome is written, so a set that does
  not fit is refused by name.
- **The check:** the run reads the set before the backup, and again in
  each post-check sample. A package on disk before and not after fails the
  run: capture, quarantine, Restore offered, the kept backup not replaced.
  A read that is not whole fails it as *unverified*. New packages are
  allowed. A failed read before the upgrade ends the run *not started*,
  nothing changed.
- **What Restore cannot bring back:** a removed package the backup does
  not cover is named on the row (the run's detail), in the incident's card
  part (`removed`, `not_restorable`) and in the note after the owner's
  Restore, without saying the desk removed it.
- Because the outcome's list bound for `deb-installed` grew past 64, a
  named read must now answer exactly the packages it asked for.
- **Tests:** the wrapper's unit tests and
  `deb_installed_with_no_package_reads_the_whole_set_in_one_query`
  (namespace); `only_a_package_gone_from_disk_is_a_removal` (core);
  `a_package_removed_during_a_system_run_fails_it_and_restore_says_it_cannot_return`,
  `an_installed_set_not_read_whole_is_never_taken_for_nothing_removed` and
  `a_named_read_must_name_exactly_what_was_asked` (exec); the signer
  cases.

**6. dpkg holds.** A selected package dpkg holds ends *needs decision*
before the backup, listed as held back, so the row offers *Upgrade without
the held-back packages*. An excluded one at its frozen version with `hold
ok installed` is kept. **Tests:**
`a_held_selected_package_needs_a_decision_before_the_backup`,
`a_held_excluded_package_at_its_frozen_version_passes_the_post_checks`, and
a core post-check case. **VM:** the case below.

**7. Which hosts get a row.**
- The daily pass maintains every host of an apt card and every enrolled
  host whose wrapper is trusted, under the host's maintenance lock, with or
  without a tracked apt card.
- The vector is read in a check bound to the host: a new signer context
  that signs only `apt-refresh`, `host-facts` and `apt-plan-system` with no
  package. Its ledger item id is `system-packages`, from which the
  follower rebuilds the same ids. A record's check no longer signs
  `apt-plan-system`.
- `host-facts` comes first: only `ID=debian` in `/etc/os-release`
  continues. A host that had a row and no longer says Debian records why;
  one that never had a row records nothing.
- An unusable observation (too many pending, a foreign architecture) is
  stored with its reason (at most 400 characters). It withdraws the
  earlier vector's offer, and the click transaction refuses it. A host
  whose wrapper is no longer trusted says so on the row first.
- **Tests:** `the_hosts_own_check_signs_only_the_vectors_reads`,
  `a_host_whose_facts_do_not_say_debian_is_neither_refreshed_nor_planned`,
  `the_vectors_check_is_bound_to_the_host_and_followed_under_the_same_ids`,
  `an_unusable_observation_withdraws_the_rows_offer`,
  `a_row_whose_host_lost_its_trusted_wrapper_says_so`, and end to end
  `the_daily_pass_reads_the_vector_of_a_host_with_no_tracked_apt_card`.

**8. Multiarch.** Any installed instance of a foreign architecture (dpkg's
`binary:Package` qualified with another architecture than `dpkg
--print-architecture`) makes the vector unusable,
`system_vector_multiarch`. This is broader than a pending instance: apt's
policy by plain name cannot be trusted for such a package, and the signed
grammar cannot name the instance. **Tests:**
`only_another_architectures_instance_is_foreign` and
`a_foreign_architectures_instance_leaves_no_vector`.

**9. The incident record.** The card part says the restore is not
automatic and carries S, X, the restart list and the tracked items. The
versions part has before, target, the effect set and after, read within
the capture's bound. The journals of up to 8 tracked units are read. A
Stop or uncertainty during the reads still ends the capture. **Test:**
`a_system_incident_names_its_selection_versions_and_tracked_journals`.

**10. Blocked-plan diagnosis.** The driver reads X before the plan, so a
moved X package wins over a blocked verdict. The wrapper records a
holdback only from apt's *held broken packages* line, and a removal only
from *remove is disabled*; any other failure stays a failed plan. apt runs
with `LC_ALL=C` and no other locale variable, so the lines are apt's
untranslated ones. **Tests:** `a_moved_excluded_package_wins_over_a_blocked_plan`,
`apt_plan_system_keeps_a_failed_plan_failed`,
`only_the_solvers_own_lines_are_solver_results`, and the environment
assertion in `apt_plan_system_diagnoses_what_it_holds_back`.

**11. An upgrade never sent.** One the desk or the ledger refused before
sending ends *not started*, with the lock released, no capture and no kept
backup. The tracked apt row had the same flaw and is fixed the same way.
**Tests:** `an_upgrade_never_sent_for_want_of_coverage_changes_nothing` and
`a_tracked_upgrade_never_sent_for_want_of_coverage_changes_nothing`.

**12. The post-check's deadline.** The chunked dpkg read carries the
sample's deadline and admits no chunk once it has passed. **Test:**
`a_post_check_chunk_is_not_admitted_once_the_window_ended`.

**13. The card id `system-packages`.** The catalog refusal is gone; the
system item is told apart by its typed `kind`, its system data and its own
item key. **Tests:** `a_card_named_like_the_system_row_still_loads` (core)
and `a_catalog_with_a_card_named_like_the_system_row_still_opens` (store,
after a reopen, the historical revision included).

**Checks.** The workspace: 164 results, 2877 passed, 0 failed, 24 ignored,
4 skipped (the three browser tests and the noexec case); clippy with `-D
warnings` and fmt clean; the release check printed *release_build_with_hooks_holds_the_marker*,
*release_build_is_static_and_hook_free* and *both releases passed their
checks* for both releases.

**VM** (test VM 1, on `bbfbd62`; six sessions, each rolled back before and
after, the VM stopped afterwards):
- A5, A8, A9, A19, A18, A6 and A7 passed as at P337. A5's and A18's
  verifications read the whole set and found nothing removed. A9 named
  *it would remove udpi-sys-old; it holds back udpi-sys-hold* from apt's
  own lines.
- **Finding 6:** with `apt-mark hold` on the selected `udpi-sys-app`, the
  full row ended *needs decision: dpkg holds udpi-sys-app; nothing was
  changed*, with no backup step. With `apt-mark hold` on `udpi-sys-base`
  and that package unticked, the other three upgraded to 1.1,
  `udpi-sys-base` left at 1.0 and still held, verified, `dpkg --audit`
  clean.
- **Finding 7:** with no card in scope, *Run check now* read the host's
  vector in its daily pass: `host-facts`, then `apt-refresh` recorded in
  the maintenance ledger as `system-packages` and ended; no card check
  started; the row showed *System packages: 1 pending*.
- **Finding 10's locale:** every `apt-get` the wrapper ran during the
  finding 6 session (53 reads of its environment) had `LC_ALL=C` and no
  other locale variable.

**Designer's calls** (besides those above):
- the whole set is read again in every post-check sample, so each
  sample's findings are whole: a run that passes reads it once, a failing
  one up to 12 times;
- the before-read is recorded as an inventory step, not a backup step;
- an eligible apt card with no typed check is still a tracked item, so its
  packages are guarded.

**Limits:** a host with any foreign-architecture instance has no usable
row; only `ID=debian` is Debian; a host never read has no row, so *the
wrapper is not trusted* shows only for a host read before; the system row
and the `os_packages` row both count pending packages (Batch 6's
wording).
