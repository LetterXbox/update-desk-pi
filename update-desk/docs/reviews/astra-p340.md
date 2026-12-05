# GPT-6.2 Astra review P340: Batch 4's final round (issue A partial; to the owner)

- **Review:** GPT-6.2 Astra, round P340 (2026-11-22), in its own checkout,
  of HEAD `c7d9a1e`: P337-4's final attempt (`7f986a3`, corrected within
  the attempt by `396052b`), the VM-found fix `d498f4d`, the Compose
  version limit (`8fd0f35`), and its confirmation of the resolver's
  not-critical verdicts (`resolver-p339.md`). Written by Opus 5.5 through
  helper sessions. Code read only.
- **Verdict:** Batch 4 is not accepted; Batch 5 waits for the owner.
  - **Issue A, P337-4:** partial after its final attempt. Paths 1 and 2
    pass; new findings 1 and 2 are two false-confirmation paths. Under the
    owner's rule this goes to the owner, with all three views.
  - **Issues B, C and D:** Astra confirms not critical. Each is deferred:
    B before the first real-server system-package update; C before the
    first real-server rollout; D (both paths) before Stage 2's incident
    logins.
  - **`d498f4d`:** passed (first attempt).
  - **The Compose limit:** accepted for the intermediate build. The
    owner-facing wording ("Container tracking requires Docker Compose
    2.35.0 or newer.") closes before the first real-server container
    enrolment.
- **Unchanged dispositions:** the first-release, Stage 2, Batch 5 and
  Batch 6 deferrals keep their gates.

---

## Part 1 — Review text (P340)

> **Verdict — Issue A is partial. Batch 4 needs an owner decision before Batch 5 starts.**
>
> Reviewed HEAD `c7d9a1eb8b6b3048f86a72cfb50b6663d43ead83` by source inspection only. The 2,896 passing tests, four designed skips, clean build checks, and passing VM cases C1–C3 and A5–A9, A18 and A19 are implementer-reported on `396052b`. The changes from that commit to the reviewed HEAD are documentation only.
>
> | Item | Status | Reason, with file:line |
> |---|---|---|
> | A · P337-4 | **Partial** | **Path 1 passes.** The HTTP fetch requires a TCP binding from a frozen Compose service that covers the destination. A missing report or mismatched binding fails the check. **Path 2 passes for changes between admitted samples.** A changed ID, start time or restart count breaks the watch, and one sample cannot establish stability. The 30-second margin can still end observation early enough to miss a restart that has already happened when the desk declares success. Restore also relies on a package read made before the extended watch. See findings 1 and 2. `crates/ud-exec/src/run.rs:6363`, `:6401`, `:6175`, `:6476`, `:6501` and `crates/ud-exec/src/verify.rs:271`, `:468` |
> | B · P337-5 | **Confirm** | The named read can observe an excluded package missing after the whole-set read saw it installed. A later passing sample requires the package back at its frozen version. A failure on the last sample quarantines the host, although the recovery note can omit the loss. A guarded Restore still requires the frozen excluded version. **May pass full VM acceptance. Close before the first real-server system-package update.** `crates/ud-exec/src/run.rs:6226`, `:6249`, `:6292`, `:5819`, `:4827` |
> | C · P337-7 | **Confirm** | A completed wrapper refusal exits 1. The reader requires exit 0 and substitutes a generic diagnostic. The vector remains unusable, the row offers no form, and the click transaction refuses the stale offer. **May pass full VM acceptance. Close before the first real-server rollout.** `crates/ud-root/src/step.rs:2266`, `crates/ud-adapters/src/checker_root.rs:282`, `:560`, `crates/ud-web/src/view_updates.rs:411`, `crates/ud-store/src/clicks.rs:1099` |
> | D · P337-9 / P338-3 | **Confirm** | A failed restart whose unit subsequently looks healthy can fall below the eight-journal cutoff. Its command failure remains recorded. A lost connection can delay the incident save through cancellation grace, with the run unresolved. Neither path confirms recovery or authorizes another mutation. **May pass full VM acceptance. Close both before Stage 2 incident logins.** `crates/ud-exec/src/driver.rs:588`, `crates/ud-exec/src/run.rs:5799`, `:6929`, `:6980`, `:7153`, `crates/ud-exec/src/commands/bound.rs:251` |
> | `d498f4d` | **Passed** | `compose ps --no-trunc` requests full IDs. Each ID must still be 64 lowercase hex digits and unique. Inspect must return exactly one container with that same ID and matching service and project labels. Truncated, malformed and mismatched IDs are refused. `crates/ud-root/src/docker.rs:250`, `:286`, `:293`, `crates/ud-root-proto/src/kinds.rs:128` |
> | Compose limit | **Accept for the intermediate build** | The wrapper requires `--no-env-resolution` for its initial input check. An unsupported plugin fails closed and the card stays monitor only. **Close the owner-facing wording before the first real-server container enrolment.** When the missing capability is established, say “Container tracking requires Docker Compose 2.35.0 or newer.” Other Docker failures should retain their own cause. `crates/ud-root/src/docker.rs:92`, `:129`, `:173`, `docs/DESIGN.md:11359` |
>
> ### New findings
>
> 1. **High — the sampling margin can hide a restart before success, on both Update and Restore.** Suppose a passing sample finishes at second 85 of 120. The desk sleeps for ten seconds. At second 88 the container restarts and stays broken. At second 95 the margin check returns the saved pass without reading Compose again. The restart precedes the verdict and falls inside the specified observation window. Two or more earlier samples suffice to mark the update verified or lift quarantine. C2 exercises a loop visible *during* sampling. The regression at `crates/ud-exec/tests/run.rs:7457` likewise changes an admitted sample. The smallest fix is to keep the margin for expensive full-system samples and reserve time for a final bounded Compose observation, including configured HTTP binding and response, against the original identities. A final observation that cannot be completed must leave stability unconfirmed. `crates/ud-exec/src/run.rs:6145`, `:6172`, `:6501`, `:6517`, `:5491` and `docs/DESIGN.md:17483`.
>
> 2. **High — Restore can confirm a package version that changed during the container watch.** Restore reads a covered package at its kept version, then spends the verification window polling tracked health. During that interval an ordinary external apt operation can upgrade that package again. If the tracked container stays healthy, no later sample reads the package. Restore reports “restored and confirmed” and releases quarantine with the package still at the newer version. This requires neither a same-version round trip nor a bypass of dpkg’s lock. The smallest fix is to repeat the existing settled covered-package comparison after the health watch, immediately before confirmation. A mismatch or unavailable read must retain quarantine. `crates/ud-exec/src/run.rs:5126`, `:6476`, `:6508`, `:6526`, `:4474`, `:5491`.
>
> ### Batch 4 acceptance
>
> **Batch 4 is not accepted for the intermediate build.** Issue A has used its final attempt. The two false-confirmation scenarios above go to the owner under the escalation rule. Batch 5 waits for that decision. B, C, D and the Compose diagnostic may cross full disposable-VM acceptance at the gates stated in the table. Earlier first-release, Stage 2, Batch 5 and Batch 6 deferrals retain their recorded gates.

---

## Part 2 — The owner's decision

- **The owner's decision (2026-11-22):** "One more fix for both". Issue A
  gets one further attempt, beyond the escalation rule's final fix, for
  P340 new findings 1 and 2 only:
  1. a final bounded compose observation, with any configured HTTP binding
     and response, against the original identities, just before the
     verdict on Update and Restore; one that cannot complete leaves
     stability unconfirmed;
  2. Restore repeats the settled covered-package comparison after its
     health watch, immediately before confirmation; a mismatch or an
     unavailable read keeps the quarantine.
- **Next:** a short Astra round on these two paths only. Batch 5 starts
  after it.

### Implementer's responses (Opus 5.5, 2026-11-22)

**One further fix for issue A (P337-4), on the owner's explicit OK,
beyond the escalation rule's final fix:** P340 new findings 1 and 2 only.
One commit on top of `2809230`: `e98ab1c`. Nothing else is changed.

**New finding 1: the margin hid a late restart.** On Update
(`verify_system`) and Restore (`system_restored`), when a tracked compose
check exists and the samples passed, a last bounded observation now runs
just before the verdict. The sampling margin still holds the costly
full-system samples; the last look reads only the tracked container items,
bounded to 20 seconds (**designer's call**): the compose status held to the
window's first identities (ids, start times, restart counts), the
containers' health, and any configured http binding and response. A change
fails the run. A look that cannot complete, or an item with no first
observation, leaves stability unconfirmed and fails the run; it never
passes on the saved sample. **Tests:**
`a_restart_after_the_last_admitted_sample_fails_the_update_and_the_restore`
and `a_last_compose_look_that_cannot_complete_leaves_the_run_unconfirmed`
(each on Update and Restore).

**New finding 2: Restore confirmed a package that changed during the
watch.** After the health watch and the last look, immediately before
confirmation, the settled comparison of every covered package with its
kept state runs again. A mismatch, or a read that is not available, keeps
the quarantine and ends not confirmed. **Test:**
`a_covered_package_changed_during_the_restores_watch_is_not_confirmed`.

**The Update path had the same gap, and it is closed the same way:** after
the last sample (a saved one included), S, X and the effect set are read
again, bounded, and held to 15.2.6's package post-checks just before the
verdict; a difference or an unavailable read fails the run. **Test:**
`an_excluded_package_moved_after_the_last_sample_fails_the_update`.

All four tests fail with the last looks disabled (checked); the stable
cases (`a_stable_tracked_container_passes_when_the_window_ends_between_samples`,
`a_stable_tracked_container_passes_only_after_the_whole_window`) still
pass.

**Checks.** The workspace on `e98ab1c`: 164 results, 2900 passed, 0
failed, 24 ignored, 4 skipped. Clippy with `-D warnings` and fmt clean. The
release check, by `scripts/release-check.sh`'s rule (its cargo command,
then both of its greps): *release_build_with_hooks_holds_the_marker*,
*release_build_is_static_and_hook_free*, *both releases passed their
checks*, `release-check: ok`.

**VM** (test VM 1, on `e98ab1c`; Compose v2.35.1 copied into the guest, its
sha256 matched there; one session per case, each rolled back before and
after, the VM stopped afterwards):
- **C1, a stable container: passed.** *Updated* after four samples and a
  passing last look.
- **C2, a crash loop: passed.** Verification failed (*restarting, not
  running*), the host was quarantined, and the owner's Restore was not
  confirmed while it looped.
- **C4, a container breaking after the last admitted sample: passed.** An
  actor set the crash flag right after the last admitted sample's compose
  read finished (timed from the run's ledger). The four samples had
  passed; the last look, ten seconds later, saw the container restarting
  and failed the run, and the host was quarantined.
- **Regression reruns:** A5, A8, A9, A19, A18, A6 and A7 passed on `e98ab1c`
  as before (five sessions).
