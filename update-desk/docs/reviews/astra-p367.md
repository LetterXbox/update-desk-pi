# GPT-6.2 Astra review P367: representative test machines

- **Review:** GPT-6.2 Astra, round P367 (2026-12-02), a milestone gate review
  in its own checkout of HEAD `e2c8115`, over the record
  [trials/machines-stage1.md](../trials/machines-stage1.md) and the harness's
  private result files. Read only.
- **Verdict:** machine A meets the representative-machine gate on `f9c09ad`
  for the exercised selection. Machine B passes the recorded legs, but its
  gate stays open: its run could not show every service it needs. The
  record's Restore wording is narrowed. No new critical defect.

## Part 1 — Review text (P367)

> **P367 — Machine A meets the representative-machine gate on `f9c09ad` for the exercised system-package selection, independently of machine B.**
>
> **Machine B passes the recorded package legs. Its gate remains open:** its run could not show every service it needs. Keep PLAN’s tick for the completed trials and distinguish the two gates beside it.
>
> **The accepted runs support the recorded outcomes, with three qualifications about what was verified.** Only documentation changed between the tested build and the reviewed head `e2c8115`.
>
> | Evidence | P367 finding |
> |---|---|
> | Item update and row Restore | On each machine the item reached its exact candidate. The finished restart command and changed systemd invocation ID prove the restart. The harness then stopped the service, the daily check detected it, and row Restore recovered the previous package inventory and left the unit running. |
> | Injected system failure and Restore | Each machine updated every ticked pending package. The unticked packages on each machine retained their version and status by architecture. Each run ended `failed_not_restored` on the deliberately stopped unit alone. **The harness started that unit before requesting system Restore.** Both Restores then ended `restored_and_confirmed`. |
> | Scope of Restore evidence | Replace “every package and service as before” with “the installed-package inventory matched, the tracked unit ran, and no monitored previously active service was lost.” The harness’s Restore comparison drops residual-configuration entries and architecture qualifiers. Its service check allows transient-unit changes. The architecture-specific dpkg comparison covers the update checks within the resolver’s recorded limits. |
> | Clean runs | Each machine updated every pending package from established origins and proved its one planned restart. This establishes endpoint recovery. Monitoring returned service and free-space reads, and each fresh scheduled pass found zero pending. |
> | Combined run | One scheduled pass read both machines. The item updates ran serially. A’s stop began and finished inside B’s verified system run. During B’s next upgrade the desk restarted, leaving the run `uncertain`. The follower recorded the upgrade command finishing, the selected package reached its candidate, and every other package name passed the per-architecture entry comparison before Accept. The earlier combined attempt stopped before this leg and earns no restart credit. |
>
> | Milestone | Gate after P367 |
> |---|---|
> | First system-package update on a selection like A's | Report the tested build, actual selection, origins, exclusions, service and Restore coverage. Confirm the proposed live selection fits that evidence and obtain explicit owner approval. |
> | First system-package update on a selection like B's | Repeat the proposed selection and Restore on a test machine where every service it needs works, and verify them before and after both operations. Exercise any package not set back here, or explicitly exclude it and verify the dependent service's health. |
> | Account update or rollout | C remains closed. Report applicable evidence and obtain owner approval. Legacy installations require supported recovery, withdrawal of old wrapper trust and re-enrolment. |
> | Stage 2 incident login | Resolve both D paths for journal selection and delayed incident saving after transport loss. |
> | Container enrolment | Settle the Compose minimum-version presentation and forward-clock case. Retain the backward-clock test gap. |
> | First public push | Mask the stock-fixture serial and settle affected history. |
> | First release | Carry forward the full P366 release gate, including both P364 template-evidence findings and the release checklist. Both P358 Copy findings remain closed. |
>
> **Critical bar:** The evidence wording needs correction. I found no new critical defect in this read-only review.

## Part 2 — Coordinator's rulings

- **Wording:** the record and PLAN say what the Restore evidence covers, in
  Astra's words.
- **A selection like machine A's:** goes to the owner for the first
  system-package update decision.
- **A selection like machine B's:** its gate is as Astra's table; nothing is
  asked of the owner for it yet.
- **Gates:** as Astra's milestone table.
