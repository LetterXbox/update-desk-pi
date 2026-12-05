# GPT-6.2 Astra review P343: issue A's further fix (partial; to the owner) and DESIGN 2.1 (accepted)

- **Review:** GPT-6.2 Astra, round P343 (2026-11-22), in its own checkout,
  of HEAD `36fe6c1`: issue A's one further fix on the owner's OK
  (`e98ab1c`, with DESIGN `36fe6c1`), DESIGN 2.1's revision for P342
  (`1099cf5`) and PLAN's Batch 5 and Batch 6 entries (`1fdf13f`). Written
  by Opus 5.5 through helper sessions. Code read only.
- **Verdict:** issue A partial; Batch 4 not accepted; Batch 5 waits for
  the owner. DESIGN 2.1 accepted for the intermediate build.
  - **P340 finding 2 (covered packages):** passed.
  - **P340 finding 1 (the last look):** partial. New findings 1 and 2: the
    last look can run before the two-minute window ends, and a successful
    reply arriving after its deadline still counts (also the last chunk of
    Update's package re-read).
  - **The designer's calls** (the 20-second bound; the package re-read on
    every passing Update): accepted.
  - **Item 13:** medium, a reachable stale offer and click; the claimed
    wrong-host dispatch does not follow, because dispatch loads the current
    card and command admission checks the destination and the host's
    recorded fingerprint. Batch 6 is appropriate, with both safeguards
    tested directly. DESIGN's explanation to be corrected.
  - **Items 11 and 12, and the PLAN entries:** resolved and complete.
- **Unchanged:** B, C, D and the Compose wording keep their P340 gates.

---

## Part 1 — Review text (P343)

> **Issue A is partial. Batch 4 is not accepted, and Batch 5 waits. I accept the DESIGN §2.1 remedies and gates for the intermediate build, with a factual correction to item 13.**
>
> Reviewed HEAD `36fe6c19aadef65861de97a7b547e6b8a25cc291` by source inspection only. The workspace checks, regression tests and disposable-VM results are implementer-reported on `e98ab1c`.
>
> | Item | Status | Reason, with file:line |
> |---|---|---|
> | P340 finding 1 — final Compose observation | **Partial on Update and Restore** | Both paths now take a fresh look. It compares identities, start times and restart counts with the saved baseline, checks health, and verifies the binding and HTTP response where configured. A failed or unavailable read prevents a pass. C4 covers a restart **before** that look. The look can still occur too early or return too late and be accepted. `crates/ud-exec/src/run.rs:6181`, `:6378`, `:6416`, `:6464`, `:6525`, `:6584` |
> | P340 finding 2 — covered packages | **Passed** | Restore repeats the settled-state comparison for every covered package after the health watch and final Compose look. A changed version, unexpected presence or absence, unsettled state, or unavailable read prevents confirmation and retains quarantine. Update also rereads the selected packages, exclusions and effect set before success. `crates/ud-exec/src/run.rs:5128`, `:6533`, `:6556`, `:4473`, `:5501`, `:6604` |
> | Designer’s calls | **Accept both choices** | Twenty seconds is a reasonable shared budget for a final look if expiry makes the result unavailable. Applying the package reread to every passing system Update closes the same version/status gap on runs without Compose. The final read checks named package states. The audit and whole-set removal evidence come from the preceding full sample. `crates/ud-exec/src/run.rs:507`, `:6189`, `:6228`, `:6282`, `:6638` |
> | Item 11 | **Resolved** | The revised wording limits catalog screening to writers that introduce text, accounts for retirement’s separate reason check, and includes concurrent-check refusal in shared Re-check admission. `docs/DESIGN.md:261`, `:267`, `crates/ud-web/src/routes/monitoring.rs:1764`, `crates/ud-web/src/routes/inventory.rs:187` |
> | Item 12 | **Resolved in design; code due in Batch 6** | Changing an SSH host to local can leave discovery permission keyed to the same host ID. Invalidating permission and requiring a fresh root save against the current identity addresses P342. `crates/ud-web/src/routes/monitoring.rs:537`, `crates/ud-store/src/auth.rs:519`, `docs/DESIGN.md:272` |
> | Item 13 | **Medium; reachable stale offer and click. Batch 6 is appropriate.** | Change a host destination while its system vector is still fresh. Cleanup leaves the enrolment, the view can still offer the row, and the transaction can commit a click containing the old destination. **The claimed wrong-host dispatch does not follow.** System and individual dispatch both load the current host card. Command admission compares its login destination to the snapshot and independently checks the host ID’s recorded SSH fingerprint. Another card retaining the old `known_hosts` line cannot satisfy those checks. `crates/ud-store/src/auth.rs:519`, `crates/ud-web/src/view_updates.rs:403`, `crates/ud-store/src/clicks.rs:1085`, `:1164`, `crates/ud-exec/src/dispatch.rs:238`, `:284`, `crates/ud-store/src/runs.rs:657`, `:697` |
> | PLAN entries | **Complete against P341 and P342** | Batch 5 carries shared account Restore eligibility and retirement of the local opt-in. Batch 6 carries items 3, 7, 12 and 13. Its command-approval criteria cover recent owner authentication, exact displayed identity and inputs, atomic storage, invalidation, every use including resumed work, direct stale-approval tests, and the separate Update click. `docs/PLAN.md:15398`, `:15410`, `:15426`, `docs/DESIGN.md:309`, `:17985` |
>
> ### New findings
>
> 1. **High — both paths can declare two-minute stability before two minutes have elapsed.** A passing sample ends at second 85. At 95 the 30-second margin ends full sampling. A fast final Compose read finishes at 97 and the package read at 99. Update can already be verified, or Restore can release quarantine. A restart at second 105 falls inside the promised window and escapes observation. The 20 seconds are a maximum duration, so they supply no minimum observation time. Keep the margin for expensive samples, but schedule the final Compose observation at the two-minute boundary with its own bounded completion period. Test a restart after the current early look and before second 120 on both paths. `docs/DESIGN.md:17669`, `crates/ud-exec/src/run.rs:6147`, `:6181`, `:6499`, `:6525`, `:6584`
>
> 2. **High — a successful wrapper reply can arrive after the final look’s deadline and still count.** For a tracked container without HTTP, suppose the wrapper observes it healthy promptly, but the terminal reply arrives after second 20, during command-recovery grace. The container can have restarted while the answer was delayed. The command follower accepts an ended reply during grace, and the final look has no elapsed-time check after the await. A subsequent package read can pass. The last chunk of Update’s bounded package reread has the same completion-time gap. Preserve command settlement and its ledger record, then reject verification evidence received past the applicable deadline. Test a **late successful reply** on both paths. The existing unavailable-look test returns a refusal and does not exercise this case. `crates/ud-exec/src/commands/bound.rs:251`, `crates/ud-exec/src/commands/follow.rs:609`, `crates/ud-exec/src/run.rs:601`, `:6585`, `:6613`, `crates/ud-exec/tests/run.rs:7598`
>
> ### Batch 4 acceptance
>
> **Issue A is partial.** The Restore package defect is closed. The two Compose timing paths can still produce false confirmation, so Batch 4 returns to the owner under the one-further-fix decision. Batch 5 waits. B retains its gate before the first real-server system-package update, C before the first real-server rollout, both D paths before Stage 2 incident logins, and the Compose wording before the first real-server container enrolment. `docs/reviews/astra-p340.md:13`, `:61`
>
> ### DESIGN 2.1 acceptance
>
> **Accepted as a design for the intermediate build.** Correct item 13’s dispatch explanation to describe a stale authorization followed by destination refusal. Keep both proposed Batch 6 safeguards and test each directly: a destination change withdraws the enrolment, and a mismatched enrolment cannot produce a new click even if it remains in storage. Close this before full VM acceptance. The dispatch guard supports keeping it in Batch 6. Native sign-in and transport remain open for the owner. `docs/DESIGN.md:285`, `:297`, `:300`, `:324`

---

## Part 2 — The owner's decision

- **The owner's decision (2026-11-22):** "Fix both, with a stop rule".
  - **One more fix** for P343 new findings 1 and 2:
    1. the last compose look is scheduled at the two-minute boundary, with
       its own bounded completion period, on Update and Restore;
    2. verification evidence received after its deadline does not count,
       for the last look and the last chunk of Update's package re-read;
       command settlement and its ledger record are kept.
  - **Then a short Astra round** on these two paths.
  - **The stop rule:** if that round finds only further timing edge cases
    in container tracking, they are deferred to before the first
    real-server container enrolment, not given another round. The full VM
    acceptance test has no container case.
- **DESIGN 2.1 item 13** is corrected in `f93a604` (a stale offer and
  click, refused at dispatch by the destination check).

### Implementer's responses (Opus 5.5, 2026-11-23)

**The owner's second further fix for issue A (P337-4):** P343 new findings
1 and 2 only. One commit on top of `1bfb794`: `dd06cef`. DESIGN 14.13 and
15.2.6 follow it.

**New finding 1: the last look could come before the window ended.** On
Update and Restore, the sampling margin still holds the costly
full-system samples. After them, the tracked containers are read each
poll, compose only, until a read starts at or after the window's
two-minute boundary; that read is the last look. Every one is held to the
window's first identities (ids, start times, restart counts), with health
and any http binding and response, and is bounded to 20 seconds from its
own start. Verification never passes before the whole window has been
observed. The package re-read follows the last look, as before.
**Designer's call:** the reads between the margin cutoff and the boundary
watch the containers rather than sleeping. **Test:**
`a_restart_before_the_windows_end_fails_the_update_and_the_restore` (a
restart after the earlier code's look and before 120 seconds, on both
paths).

**New finding 2: late evidence counted.** A verification read answered
after its deadline is now unavailable to the verdict, which leaves the run
unconfirmed and fails it; command settlement and its ledger record are
unchanged. This covers each compose look on both paths, the last chunk of
Update's package re-read, and Restore's covered-package re-read, which had
the same gap (it had no deadline at all) and is now bounded to 20 seconds.
**Tests:** `a_last_look_answered_after_its_deadline_does_not_count`
(Update and Restore), `a_last_package_read_answered_after_its_deadline_does_not_count`,
`a_restores_last_package_read_answered_after_its_deadline_does_not_count`.

Each of these tests fails with the fix disabled (checked); the stable
cases (`a_stable_tracked_container_passes_when_the_window_ends_between_samples`,
`a_stable_tracked_container_passes_only_after_the_whole_window`,
`a_restore_confirmation_passes_when_the_window_ends_between_samples`)
still pass.

**Checks.** The workspace on `dd06cef`: 164 results, 2904 passed, 0
failed, 24 ignored, 4 skipped. Clippy with `-D warnings` and fmt clean. The
release check, by `scripts/release-check.sh`'s rule: both releases'
*release_build_with_hooks_holds_the_marker* and
*release_build_is_static_and_hook_free*, *both releases passed their
checks*, `release-check: ok`.

**VM** (test VM 1, on `dd06cef`; Compose v2.35.1 copied into the guest, its
sha256 matched there; one session per case, each rolled back before and
after, the VM stopped afterwards):
- **C1, a stable container: passed.** *Updated*, its verdict about two
  minutes and fifteen seconds after the upgrade ended, after four samples
  and the last look at the boundary.
- **C2, a crash loop: passed.** Verification failed (*restarting, not
  running*), the host was quarantined, and the owner's Restore was not
  confirmed while it looped.
- **C4, a break right after the last admitted sample: passed.** The next
  look saw the container restarting and failed the run.
- **C5, a break between the earlier code's look and 120 seconds:
  passed.** The first look past the margin cutoff passed (where the earlier
  code gave its verdict); an actor timed from the run's ledger then set the
  crash flag 8.4 seconds before the 120-second mark; the look at the
  boundary saw the container restarting and failed the run, quarantining
  the host.
- **Regression reruns:** A5, A8, A9, A19, A18, A6 and A7 passed on `dd06cef`
  as before (five sessions).
