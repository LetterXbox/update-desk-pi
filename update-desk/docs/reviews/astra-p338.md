# GPT-6.2 Astra review P338: the P337 answers (changes required)

- **Review:** GPT-6.2 Astra, round P338 (2026-11-22), in its own checkout,
  of HEAD `1563f2e`: the answers to P337 (`f862866`, `28505cb`, `e4386fd`,
  `cabcf38`, `bbfbd62`), PLAN's *As built (Batch 4)* (`51ef93f`), DESIGN
  `0cea6ca` and Part 2 of `astra-p337.md`. Written by Opus 5.5 through
  helper sessions. Code read only.
- **Verdict:** **changes required.** Batch 4 is not accepted; Batch 5
  waits.
  - **Passed:** P337-1, 6, 8, 11, 12 and 13.
  - **Partial:** P337-2, 3, 4, 5, 7, 9 and 10. The verdict line's "seven
    pass and six partial" is a slip; the table and the closing count give
    six passed and seven partial.
  - **New findings:** three. P338-1 (high) counts under P337-3, and P338-3
    (medium) under P337-9. P338-2 (high) is new.
  - **Designer's calls:** all accepted, some with conditions.
- **The owner's escalation rule:**
  - **P337-2, 3 (with P338-1), 4, 5, 7, 9 (with P338-3) and 10:** first
    attempt failed. The next fix is the **second attempt**. If P339
    doesn't pass one, it goes to the `astra-issue-resolver`.
  - **P338-2:** new, so the next fix is its first attempt.
- **Unchanged dispositions:** P331-3 and P331-4 keep their first-release
  gate. P333-4 and P333-5 keep their gate before Stage 2's incident logins.
  The Batch 6 deferrals keep their recorded gates.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P338)

> **Verdict — changes required.** Seven P337 findings pass and six are partial. Batch 4 still permits a service restart the owner did not see and a successful update after the desk observed a removal.
>
> I reviewed HEAD `1563f2e` read-only, including the implementation through `bbfbd62` and the revised DESIGN and PLAN. Build, test and disposable-VM results are implementer-reported evidence. I made no edits, ran no builds or tests, and contacted no host. File references are relative to `update-desk/`.
>
> ## P337 finding status
>
> | ID | Status | Reason |
> |---|---|---|
> | 1 | Passed | The system-operation allowlist runs before the individual verb rules. Ordinary tracked `apt-upgrade`, `apt-install` and `apt-plan` cannot use the system scope. The system upgrade still requires the frozen selection, origins and coverage. `crates/ud-adapters/src/root.rs:1281`, `:1352`, `:1379` |
> | 2 | Partial | The desk records guard-only packages and the signer requires their names. An extension of coverage can still discard an established expectation. Suppose the guard records `helper` at version 1, an outside updater removes it, and the new selected package version needs it. The plan can now name it as a new dependency. The coverage backup records absence, and both the driver and signer drop `helper` from the tracked part because it is now covered. The locked comparison can accept absence and proceed. Compare each newly covered starting state with its previously recorded guard expectation before allowing that transition. `crates/ud-core/src/system.rs:252`, `crates/ud-exec/src/run.rs:1854`, `:4783`, `crates/ud-adapters/src/root.rs:2122` |
> | 3 | Partial | Current scope, checker acceptance and shared-unit membership are now derived correctly. The page and POST still evaluate eligibility at different times. Moving an already accepted card into scope after render can add its service to the click while the catalog and vector revisions stay unchanged. The transaction compares two POST-time answers and admits the unseen restart. See P338-1. `crates/ud-web/src/routes/updates.rs:365`, `crates/ud-store/src/clicks.rs:1118` |
> | 4 | Partial | The three phases now exercise service, process and HTTP checks for tracked apt items. An unavailable `proc-read` still goes through `TrackedChecks::read` as a failed process check. A refused read and a completed read finding zero processes produce the same `ok: false` classification. Also, `tracked` drops every non-apt card. An in-scope checker-accepted application with another update method and a supported process check can stop during a system upgrade without affecting verification. Freeze applicable health checks independently of apt package membership and preserve the reader’s three outcomes. `crates/ud-core/src/system.rs:392`, `crates/ud-exec/src/run.rs:2984`, `:6230` |
> | 5 | Partial | Each whole-set read is sealed and bounded, and a persistent observed loss reaches the row and incident. The sampling loop can discard decisive evidence. If sample one observes an outside-coverage removal and sample two sees the package reinstalled, the run can report `UPDATED` and replace the kept backup. A failed whole-set read followed by a successful read can also pass. If a later read fails after a removal, its empty removal list can erase the package name from recovery reporting. Persist the first decisive inventory failure and end verification on it. `crates/ud-exec/src/run.rs:6063`, `:6074`, `:6087`, `:6113` |
> | 6 | Passed | A selected dpkg hold reaches *needs decision* before backup. An excluded held package at its frozen version passes the post-check. The reported real-hold VM cases exercise both outcomes. `crates/ud-exec/src/run.rs:5676`, `:5841`, `crates/ud-core/src/system.rs:318` |
> | 7 | Partial | Host-bound scheduling and the persisted oversized and multiarch refusals fix both original examples. A first successful Debian identification followed by a failed refresh still leaves no row or reason. A completed vector attempt returning another refusal can leave a previous offer actionable until expiry. Persist the reason once Debian eligibility is established and withdraw the offer on an unusable observation. `crates/ud-adapters/src/checker_root.rs:529`, `:540`, `:568`, `crates/ud-web/src/scheduled.rs:333`, `crates/ud-web/src/view_updates.rs:346` |
> | 8 | Passed | Before deriving the pending vector by plain name, the wrapper checks installed binary identities against the native architecture. An installed foreign instance refuses the entire vector, and that refusal withdraws the offer. The separate whole-set identity issue is P338-2. `crates/ud-root/src/step.rs:569`, `crates/ud-adapters/src/checker_root.rs:565` |
> | 9 | Partial | The incident now names S, X, effects and tracked items, and accurately describes owner-started Restore. If the after-version read fails, the versions part is still marked *collected*. The backups part also says the backup recorded no check even when the pre-backup step contains its results. Eight slow journal reads can exceed the two-minute capture limit. Mark unavailable parts accurately, copy the recorded checks, and enforce the common deadline described in P338-3. `crates/ud-exec/src/run.rs:6498`, `:6665`, `:6706`, `:6784` |
> | 10 | Partial | The driver checks X before the solver, and ordinary apt errors no longer establish a holdback. The new early real-hold path compares only the version of X. If an excluded package was removed but dpkg retains its configuration and version, and S has a real hold, this path returns *needs decision* before the driver can report the excluded package’s disappearance. Require a settled installed status as well as the frozen version before returning the early hold verdict. `crates/ud-exec/src/run.rs:5816`, `:5825`, `:5858` |
> | 11 | Passed | Failure to extend coverage before dispatch now ends both system and tracked apt upgrades as *not started* when the recorded calls establish no possible package change. The run releases the lock and preserves the prior kept backup. The separate mismatch and uncertain-operation paths remain necessary. `crates/ud-exec/src/driver.rs:550`, `:690`, `crates/ud-exec/src/run.rs:5533`, `:5729` |
> | 12 | Passed | The named dpkg reader receives the verification deadline, checks it before admitting each chunk and passes it to the root call. `crates/ud-exec/src/run.rs:5034`, `:6139` |
> | 13 | Passed | A historical catalog may again contain the card ID `system-packages`. The synthetic click has a distinct kind and item-key derivation. Maintenance following reconstructs the stored request identity without looking up a card by that spelling. `crates/ud-core/src/system.rs:13`, `:52`, `crates/ud-web/src/scheduled.rs:479` |
>
> ## Designer’s calls
>
> | Call | Ruling | Reason |
> |---|---|---|
> | Use the latest completed checker answer for the current card, enrolment and settings, and exclude `monitor_only` | Accept | It gives the click a reproducible eligibility rule. The rendered restart membership must also be bound to the click. |
> | Retain eligible apt cards without typed checks | Accept, with a wording correction | They remain tracked. Their packages enter the comparison through coverage, X, or membership in a unit the run may operate. A card with no unit does not by itself add all its packages to the guard. `crates/ud-core/src/system.rs:430` |
> | Stop before dispatch on an unsettled guard package | Accept | The wrapper needs a settled starting state. Extending coverage must preserve that evidence under P337-2. |
> | Use the unit’s listener for HTTP, and fail a completed process read that finds no process | Accept | Both predicates test the declared health condition. A missing process report needs the separate *unavailable* result under P337-4. |
> | Cap an unusable-vector reason at 400 characters | Accept for the current fixed reasons | They fit the store’s actual limit of 400 **bytes**. The cap preserves enough information for the owner to distinguish the refusals. `crates/ud-store/src/system.rs:108` |
> | Use one whole-set read, bounded at 512 KiB and 16,384 entries, and refuse duplicate names | Accept | At the reported 67 bytes per entry, roughly 7,700 packages is a sizing estimate. The serialized byte limit determines what fits. `installed_set_too_large` is preferable to accepting a prefix. Duplicate-name refusal handles coexisting instances. P338-2 covers replacement between reads. |
> | Record the before-read as inventory and end *not started* if it fails | Accept | The evidence is recorded before backup or upgrade and does not confer restore coverage. |
> | Repeat the whole-set read during verification, up to 12 samples | Accept only for retryable health failures | A fresh whole read is reasonable while waiting for a service to recover. An observed removal or an incomplete required inventory is terminal under the coordinator’s ruling. The count is up to 12 **post-update** reads, in addition to the before-read. |
> | Refuse the vector for any installed foreign-architecture instance | Accept | The current signed grammar cannot express those identities reliably. The broader refusal costs availability on multiarch hosts and gives the owner an explicit reason. |
> | Use `ID=debian` only | Accept | This gives the intermediate build a definite distribution boundary. `ID_LIKE=debian` alone does not establish eligibility. |
> | Show no row before the host has ever been read | Accept while distribution is unknown | Once `host-facts` has established Debian, a failed first refresh is a known reason the row is unavailable. P337-7 applies at that point. A previously observed host that loses wrapper trust should continue to show the reason. |
> | Refresh under the host maintenance lock independently of tracked cards and `os_packages` | Accept | This implements revised §15.2.6. The §3.7.3 evidence reader retains its own read contract. Duplicate pending-count wording can remain at its Batch 6 gate. |
> | Use `system-packages` as the host-check ledger item ID | Accept | Following uses the persisted request, check, host and enrolment identities. A card may share the display spelling. |
> | Apply the no-dispatch outcome to tracked apt upgrades | Accept | The same coverage failure establishes the same fact on either row. *Not started* and lock release are correct when an upgrade was never sent and no earlier unresolved change exists. |
> | Edit migration `0050_system_vector` in place | Accept for this intermediate build | Batch 4 is unreleased and unaccepted. An existing development database that already applied the earlier 0050 will need recreation or explicit conversion. A fresh migration pass does not verify that development-only transition. |
> | Bound journal collection to eight units | Accept the count bound | Prioritize units whose checks or restarts failed, identify omitted units, and apply the incident-wide time limit. Alphabetical truncation can otherwise omit the unit that caused capture. `crates/ud-exec/src/run.rs:6682`, `:6701` |
>
> ## New findings
>
> 1. **High — a stale page can authorize an undisplayed restart.** Render the row with a pending package whose accepted service card is outside scope. Add that card to scope in another session and submit the original form. Its package, catalog, enrolment and vector fields still match. The POST recomputes the restart list from current scope, and the transaction approves the same new list. **Smallest fix:** bind the rendered package-to-unit mapping to the form, for example with a digest, and compare it with the mapping derived inside the click transaction before accepting the selected packages. Exercise a scope-only change with the vector and catalog held constant. `crates/ud-web/src/view_updates.rs:349`, `crates/ud-web/src/routes/updates.rs:265`, `:365`, `crates/ud-store/src/clicks.rs:1118`
>
> 2. **High — the new removal inventory loses package architecture.** If an outside package operation replaces a native instance with a foreign instance of the same name between the two sealed reads, each read can contain exactly one instance. The duplicate check passes, and both inventories contain the same plain name. With S, X and health otherwise correct, the desk can report success despite the native instance’s removal. **Smallest fix:** retain the architecture-qualified identity for the removal comparison, or apply the same foreign-instance refusal to each whole-set read and treat that refusal as terminal. `crates/ud-root/src/store.rs:644`, `crates/ud-core/src/system.rs:38`, `:46`
>
> 3. **Medium — journal fan-out can overrun the incident-wide capture deadline.** With eight tracked units, even seven successful journal replies taking 18 seconds each consume 126 seconds before the remaining journal and host facts. Each iteration starts a fresh 20-second allowance. **Smallest fix:** derive one deadline from capture start, clamp each source to the earlier of its own deadline and the common deadline, and save the remaining parts as *not attempted* when time expires. `crates/ud-exec/src/run.rs:6452`, `:6701`, `:6706`, `:6801`, `:6887`
>
> ## Batch 4 acceptance
>
> **Batch 4 is not accepted for the intermediate build. Batch 5 must wait.** The blockers are P337-2, 3, 4, 5, 7, 9 and 10, counting P338-1 under P337-3 and P338-3 under P337-9, plus the whole-set identity defect P338-2.
>
> That is **seven partial and six passed** in the table. All partial findings have had one fix attempt. P331-3 and P331-4 retain their first-release gate, P333-4 and P333-5 retain their Stage 2 incident-login gate, and the existing Batch 6 deferrals retain theirs.

---

## Part 2 — Responses

- P337-2, 3, 4, 5, 7, 9 and 10 (with P338-1 and P338-3): second attempt.
- P338-2: first attempt.

### Implementer's responses (Opus 5.5, 2026-11-22)

Five commits on top of `38bad5b`: `fe10700` (the wrapper), `28eb111` (the
signer and the vector read), `d4fe1b2` (tracked items and the click),
`e1519e1` (the run) and `22440f9` (the row's form and the daily read).
P337-4's scope follows the coordinator's rulings; three parts of it are
**limits, not fixes**, listed under P337-4 below. P331-3, P331-4, P333-4,
P333-5 and the Batch 6 deferrals are not touched.

**P337-2 (second attempt): a newly covered guard package.** When the
coverage backup newly covers a package the guard recorded, the desk
compares the backup's starting state with the guard's expectation, both
ways: a recorded version now absent, and a recorded absence now present.
A difference refuses the transition: the upgrade is never sent, and the run
ends *not started*, naming the package. **Test:**
`a_guard_package_newly_covered_must_be_as_the_guard_recorded_it` (both
directions).

**P337-3 with P338-1 (second attempt): the tracked items the page
showed.** Both of the row's forms (the row and *Upgrade without the
held-back packages*) carry the digest of the tracked items the page was
rendered with (`tracked_sha256`, over the whole frozen list). The click
transaction derives the list again and must find the same digest; a
repeated click id must too. A scope-only change after the page was shown is
*out of date: the host's tracked items changed*. **Tests:**
`a_scope_change_after_the_page_was_shown_refuses_the_click` (store, the
vector and catalog held constant) and
`a_page_shown_before_a_scope_change_cannot_click` (web, the digest taken
from the rendered page). **VM:** the P338-1 case below.

**P337-4 (second attempt): health checks.**
- **Three outcomes:** a process read that is refused, or that carries no
  report, is now *unavailable*, not a failed check; so is a compose read.
  **Test:** `an_unavailable_process_read_is_not_a_failed_process_check`.
- **Beyond apt cards:** every in-scope, checker-accepted card on the host
  is a tracked item, whatever its update method, with the checks the desk
  can read: a system item's service unit, the process check, the http check
  (fetched without a listener read when no unit is tracked), and a
  container's `compose` check. **Test:**
  `every_eligible_card_is_tracked_with_the_checks_the_wrapper_can_read`
  (an npm card, an apt card and a container card).
- **The compose check** (the coordinator's ruling 3): a compose field on
  tracked items; `compose-status` is signed in a system run only for a
  tracked item's compose file and services; it is read before the backup,
  after the upgrade and after Restore. It passes when each service has its
  expected containers, all running, each with a health check *healthy*.
  **Tests:**
  `a_tracked_compose_check_is_read_before_the_backup_after_the_upgrade_and_after_restore`
  (one phase each: passed before the backup, failed after the upgrade,
  Restore not confirmed while it fails),
  `an_unreadable_compose_status_is_unavailable_not_failed`, and the
  signer's refusal of an untracked file, other services, and more services
  in `a_system_run_signs_only_its_frozen_selection`.
- **Limits, not fixes** (the coordinator's rulings 1, 2 and 4):
  1. A user-level card's service unit is not read in a system run: the
     wrapper never addresses a user manager. Its process and http checks
     are read. This closes in Batch 5, with account reads through
     `checked_login` (15.2.4).
  2. A root-owned npm card's unit is treated as user-level, with the same
     limit, until the checker's system or user classification reaches the
     run. This closes in Batch 5.
  4. `command` checks are not run in a system run; their approval is Batch
     6's recorded gate.

**P337-5 (second attempt): the decisive inventory.** A removal, or a
whole-set read that is not whole (refused, failed, or the before-read not
recorded), is recorded at once as an inventory step and ends the
verification: no later sample runs, so none can erase it. Only health
failures are sampled again, up to 12 post-update reads. The names Restore
cannot bring back come from that step. **Test:**
`the_first_decisive_inventory_finding_ends_the_verification`, Astra's three
sequences: removed then reinstalled, a failed read then a whole one, and a
removal then a failed read (the name kept); each fails with one sample and
no kept backup.

**P337-7 (second attempt): reasons once Debian is established.** After
`host-facts` says Debian, a failed refresh, a failed read, any other
refusal and a malformed vector are each an unusable observation. Its reason
is the desk's own text and the refusal's code: the failure's own text is cut
at 160 bytes, within the store's 400. A host whose earlier vector was
usable, and whose packages then cannot be read at all, records why, which
withdraws the offer. A host that loses wrapper trust, by re-enrolment or a
change of the trusted release, shows that reason first. **Tests:**
`a_debian_host_whose_vector_read_fails_records_why_within_the_bound`, the
refresh and refusal cases in the vector tests,
`a_row_whose_host_facts_cannot_be_read_is_withdrawn` and
`a_row_whose_host_lost_its_trusted_wrapper_says_so` (both ways).

**P337-9 with P338-3 (second attempt): the incident.**
- **One deadline:** two minutes from the capture's start, which clamps each
  source's own 20 seconds. A source that could no longer start, its `go`
  having under 10 seconds left, is saved as *not attempted*.
- **Accurate parts:** the versions part is *failed* when its read failed,
  and *not attempted* when nothing was read. The backups part carries the
  pre-backup checks' results.
- **Journals:** failed units first, then the units the run may restart,
  then the rest; any left out are named (`omitted`).
- **Test:**
  `the_capture_reads_failed_units_first_and_stops_at_its_two_minutes` (ten
  tracked units, the failing one last alphabetically and read first; slow
  journal reads; the rest named as omitted; the host part not attempted;
  the backups part's checks).

**P337-10 (second attempt): the early hold verdict.** Each package of X
must be at its frozen version and settled installed (`ii ` or `hi `)
before the real-hold verdict; otherwise the item is *changed since the
click*, naming dpkg's status. **Test:**
`an_excluded_package_removed_but_remembered_wins_over_a_real_hold` (X at
`rc ` with its version kept, S held).

**P338-2 (first attempt): the whole set's identity.** I chose the refusal:
a whole-set read with an instance on disk of a foreign architecture (its
`binary:Package` qualified with another architecture than `dpkg
--print-architecture`) is refused as `system_vector_multiarch`, and P337-5
makes that refusal terminal. **Tests:**
`a_foreign_instance_a_name_twice_or_too_many_refuses_the_whole_set` and the
namespace test `deb_installed_with_no_package_reads_the_whole_set_in_one_query`
(a single foreign instance).

**Checks.** The workspace: 164 results, 2889 passed, 0 failed, 24 ignored,
4 skipped; clippy with `-D warnings` and fmt clean; the release check
printed *release_build_with_hooks_holds_the_marker*,
*release_build_is_static_and_hook_free* and *both releases passed their
checks*.

**VM** (test VM 1, on `22440f9`; six sessions, each rolled back before and
after, the VM stopped afterwards):
- A5, A8, A9, A19, A18, A6 and A7 passed as at P337; A9 again named the
  removal and the holdback from apt's own lines.
- **P338-1:** with `udpi-demo-a` out of scope, the row's form was saved;
  `udpi-demo-a` was put back in scope through the scope API; the saved form
  was posted: *409, this page is out of date: the host's tracked items
  changed since the page was shown*; no run was claimed, nothing changed.
- P337-6 and P337-7 passed again (the holds; the daily pass with no card in
  scope, `apt-refresh` recorded as `system-packages` and ended).
- All 54 `apt-get` environments read during the P337-6 case had `LC_ALL=C`
  alone.
- **No compose case:** the VM has no container card (no Docker; its Debian
  mirror is off for the system cases), so the compose check rests on the
  run tests.

**Designer's calls:** a tracked container's compose check judges running
and health, not image identity, as the run does not update it; the
tracked items' digest covers the whole frozen list; the journals' order is
failed units, restart units, the rest.
