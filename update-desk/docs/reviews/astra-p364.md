# GPT-6.2 Astra review P364: the co-installed instances' comparison closed; template evidence partial on attempt 2

- **Review:** GPT-6.2 Astra, round P364 (2026-12-01), in its own checkout of
  HEAD `16bd102`. A confirmation round over `809d68d8..16bd102`: the template
  units at attempt 2, the comparison of co-installed instances, the manual
  recovery's limits. The code was written by Opus 5.5. Code read only; the
  checks, the without-fix runs, the binary hashes and the VM results are as
  the implementer reported them.
- **Verdict:** the comparison and the manual recovery's text are closed. The
  template evidence is partial: an unusable identity and an identity-only
  answer to a full-property request are still accepted. Astra shows no
  critical scenario. The credited run waits for the resolver.

## Part 1 — Review text (P364)

> **P364 verdict at `16bd102`. The co-installed-instance comparison is closed. Template-unit evidence is partial on attempt 2. Hold the credited VM acceptance on `f9c09ad` pending the resolver ruling.** The queue now preserves the second batch, and step 7 refuses an incomplete system-unit closure. Two evidence checks remain insufficient. A malformed identity can establish an empty template expansion, and an identity-only reply to a full-property request can stand in for the missing reboot evidence. Both can change the checker’s verdict. I found no realistic scenario in which either bypasses the owner’s click or the wrapper’s independent checks and causes a critical host change.
>
> Source references are relative to `update-desk/`.
>
> | Item | Ruling |
> |---|---|
> | 1. Template units | **Partial, attempt 2.** The queue, the 512-unit boundary, separate storage of enumerated roots, and all three requested acquisition-to-verdict regression paths are confirmed by inspection. A usable identity and a full-property answer are still insufficiently checked. No critical scenario shown. |
> | 2. Co-installed instances | **Closed, attempt 1.** For packages subject to the comparison, both snapshots must contain the same unique architectures. Versions and allowed trigger transitions are checked within each pair. |
> | 3. Manual recovery | **Closed.** The page tells the owner to identify the previously installed builds, inspect apt’s proposal, and account separately for added packages and changed files. It makes no claim of verified recovery. |
> | 4. Designer’s calls and stored evidence | **Accept the design.** Preserve the enumerated roots independently, add matching instances found in the facts, prefer unavailable when the system closure is incomplete, and check identity on every full read. The implementation qualifications are under item 1. A fresh check is the appropriate recovery for old evidence. |
> | 5. Regressions and gates | **Hold the credited run for the attempt-2 ruling.** I found no further regression in the reviewed range that changes a milestone. Git shows that only `docs/PLAN.md` changed after `f9c09ad`. |
>
> ### Template evidence
>
> The shared reader now deduplicates names when enqueuing them and drains only the batch it will read. Both system and user manager calls use it. For the system reboot judgment, unread work at the 512-unit limit or a refused dependency marks the closure incomplete, and step 7 returns unavailable before judging its subjects. A successful enumeration with no matches is represented by `Some([])`. Failed enumeration leaves `None`. The evaluator requires the list when a package ships or extends a template and looks up every listed root. `crates/ud-adapters/src/checker.rs:2562,2613,2644,2656,2890,2906`, `crates/ud-core/src/checker.rs:3291,4743,4754,4760`.
>
> Two concrete replies distinguish what the implementation establishes from what P363 requested.
>
> 1. **A malformed identity can count as a successful alias search.** For a listed `other@x.timer`, a block containing `Id=invalid` and `Names=invalid other@x.timer` passes `show_names`. The code checks field multiplicity and membership, but `invalid` cannot identify a systemd unit. With no other match, acquisition can store `Some([])` for the package’s timer template. The existing malformed-identity tests cover a missing field, duplicate blocks, and names that disagree. They miss an unusable `Id` repeated in `Names`. An ordinary alias remains compatible because the requested name may differ from the canonical `Id` when both occur in `Names`. An unrelated valid instance is filtered after identity checking. `LoadState=not-found` itself does not cause the new identity guard to refuse. An unusable response cannot establish absence. `crates/ud-adapters/src/checker.rs:2513,2530,2587`, `crates/ud-adapters/tests/checker_acquire.rs:798`.
> 2. **A full-property request can succeed with only identity evidence.** Consider an enumerated package timer whose identity lookup succeeds. If its subsequent full-property reply contains only the correct `Id` and `Names`, the adapter accepts the block and creates a default `UnitFact` with empty actions and dependencies. Once the queue drains, `complete` is true. For an ordinary timer, the evaluator sees no reboot action, so an otherwise passing card can be accepted even though acquisition never established the timer’s action. This case needs a distinction between a property legitimately absent for a unit type or load state and a reply that supplies no safety properties at all. `crates/ud-adapters/src/checker.rs:2142,2633,2656`, `crates/ud-core/src/checker.rs:968,4709,4821`.
>
> The requested regressions do exercise acquisition through verdict. They place the unsafe timer across the 128-unit batch boundary and at exactly 512 total units, check safe and unsafe over-limit sets, and inject incomplete identity replies for an alias-only match. The two cases above fall outside their assertions. These are source-level counterexamples. Neither was observed on a VM. The wrapper retains its independent package and live-unit checks. Under the project’s two-attempt rule, the **astra-issue-resolver** should rule on these two remaining paths before the coordinator credits a run or commissions another fix. `crates/ud-adapters/tests/checker_acquire.rs:461,710,736,798`, `crates/ud-root/src/units/show.rs:530`, `docs/DESIGN.md:6323`.
>
> ### Package comparison, recovery and replay
>
> The architecture map rejects duplicates on either side before pairing. Equality of the key sets catches additions, removals and architecture substitutions. Comparing versions inside each pair catches versions exchanged between two architectures even when the package-level version multiset stays identical. The permitted clearing of awaited triggers is checked on that same pair. The existing package-step exemption for its own effect set still applies. The separate checkpoint continues to compare whole records. This closes the reported false refusal without expanding support for dispatching triggers to co-installed recipients. `crates/ud-root/src/step.rs:1015,1029,1045,1114,2548`, `docs/DESIGN.md:9869,9891`.
>
> The recovery page identifies the retained archives and makes selection conditional on knowing which builds were installed. Reading the archive’s fields identifies its contents. Independent evidence must supply the earlier installed identity. Reviewing apt’s proposal and accounting for other changes are necessary limits on this manual procedure. The implementer’s reported successful leg covers its known package. `crates/ud-store/src/recovery.rs:592`, `crates/ud-exec/src/run.rs:4504`, `docs/PLAN.md:20865`.
>
> There are two different effects on stored evidence. First, **every prior-version stored verdict** fails the current reliability-version check, including verdicts for cards without templates. Second, when old input is evaluated again, the missing `template_instances` field deserializes as `None`. A package-template card cannot reconstruct an authoritative empty list from the unit facts that happened to survive. Inputs with an explicitly incomplete system closure also lose their earlier eligibility where that closure is required. `systemctl-show` version 5 records the new acquisition rules. A fresh card check reacquires current evidence and can restore eligibility if the host supplies it. `crates/ud-core/src/checker.rs:45,493,3291,4754`, `crates/ud-core/src/reliability.rs:138`, `crates/ud-adapters/src/checker.rs:75,311`.
>
> ### Milestones at `16bd102`
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | Existing credit remains on `93ba5f0` within its recorded scope. Resolve the attempt-2 disposition, identify the cleared staged binaries by hash, then run the whole acceptance once. The `f9c09ad` preflight earns no acceptance credit. |
> | Representative test-machine acceptance | Wait for the cleared build’s complete VM acceptance and the owner’s go-ahead. Exercise the target’s origins, exclusions, required services and Restore. |
> | First real-server account update or rollout | C remains closed. Report applicable evidence and obtain explicit owner approval. Legacy Pi-per-user installations require supported recovery, withdrawal of old wrapper trust on other hosts and re-enrolment without database editing. |
> | First real-server system-package update | **Blocked.** Complete the representative test machine with its actual package selection, usable origins, service coverage and Restore. Preserve corrected A40, follower waits, B and closing inventory. Report the build and results and obtain explicit owner approval. |
> | First Stage 2 incident login | Resolve both D paths covering failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle Compose 2.35.0 minimum-version presentation and the forward-clock case. Retain the backward-clock last-look test gap. C1 used 2.35.1. |
> | First public push and first release | Mask the remaining stock-fixture serial and settle the affected history before public push. Carry forward P353(a/b), restart and follower timing, reads across withdrawal, legacy trust and recovery presentation, Decision 57 executor retirement with reachable coverage, and the signed container pre-start read for the release enabling Update. Retain the P360/P361 reader and Copy deferrals, linked-keyring and ambiguous-origin support where needed, the MariaDB and Valkey limits, refusal wording and the release checklist. Both P358 Copy findings remain closed. |
>
> I verified the checkout, commit range, source and test assertions read-only. **3,016 passed, zero failed, 137 ignored and four skipped**, the without-fix failures, release checks, binary builds and hashes, and all Restore and service observations on the VMs are implementer-reported. I ran no tests or builds and contacted no host. `docs/PLAN.md:20809,20856,20875,20881`, `docs/reviews/astra-p363.md`, Parts 1 and 2.

## Part 2 — Coordinator's rulings

- **The comparison of co-installed instances** and **the manual recovery's
  limits:** closed. The designer's calls are accepted.
- **Template evidence:** not passed on attempt 2. The two remaining paths go
  to the resolver before any credited run or further fix.
- **Gates:** as Astra's milestone table.
