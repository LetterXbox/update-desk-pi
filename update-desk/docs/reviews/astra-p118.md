# GPT-6 Astra review P118: the P117 design answers

- **Review:** GPT-6 Astra, round P118 (2026-11-01), in its own worktree,
  of `git diff b362d96..704c3b7`: the answer to P117 in DESIGN section 14
  and PLAN milestone M8.
- **Verdict:** **changes required**. P117-C1 and C2 are resolved, with
  P116-C1, C2, P115-C2, C6 and P114-C9, C10. One new finding (P118-C1)
  remains, behind P117-C3, P116-C4, P115-C1 and P114-C6. The owner
  decisions and the designer's additions of DESIGN 14.12 were not
  reopened. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`704c3b7`.

---

## Part 1 — Review text (P118)

> **CHANGES REQUIRED**
>
> Reviewed `b362d96..704c3b7` at `704c3b7`. One blocking apt-enforcement gap remains. Q1–Q6, the settled authority model and the seven designer’s additions were not reopened.
>
> | Finding | Status | Assessment |
> |---|---|---|
> | P117-C1 | Resolved | Durable *launching* precedes submission; a launch crash cannot justify *not run*. |
> | P117-C2 | Resolved | Cancellation releases the lock before stopping; `record-result` preserves cancellation intent. |
> | P117-C3 | Partly resolved | Pre-install effective-configuration checking addresses the existing-drop-in example, but misses intermediate package configurations. P118-C1. |
> | P116-C1 | Resolved | Launch/cancel serialization and conservative crash reconciliation address the remaining race. |
> | P116-C2 | Resolved | Durable results and the revised cancellation sequence address the remaining completion defect. |
> | P116-C4 | Partly resolved | Incoming units are checked, but the whole apt transaction is not covered. P118-C1. |
> | P115-C1 | Partly resolved | Explicit service checks remain sound; apt can still expose an unchecked reboot effect. P118-C1. |
> | P115-C2 | Resolved | Signed control messages, supervision, durable results and cancellation now form a workable interface. |
> | P115-C6 | Resolved | Negative execution conclusions require durable exclusion; reboot identity and uncertainty handling remain specified. |
> | P114-C6 | Partly resolved | Signed scope and removal refusal remain sound; the apt reboot boundary remains incomplete. P118-C1. |
> | P114-C9 | Resolved | The remaining launch/completion defects are addressed; uncertainty retains exclusion. |
> | P114-C10 | Resolved | Durable consumption, cancellation and approval reconciliation address the remaining lifecycle defect. |
>
> **P118-C1 — High — A safe final candidate configuration does not establish safety during installation.**
>
> `update-desk/docs/DESIGN.md:5621`, `update-desk/docs/PLAN.md:2893`
>
> The checker combines candidate unit files with existing and candidate drop-ins before running apt. Apt does not expose that combined configuration atomically.
>
> A concrete counterexample:
>
> 1. Installed packages A and B have a safe configuration.
> 2. A’s candidate introduces `FailureAction=reboot`; B’s candidate supplies a drop-in resetting it to `none`. The combined candidate passes.
> 3. B’s new version has a versioned `Pre-Depends` on A’s new version. A must therefore be configured before B is unpacked.
> 4. A’s ordinary maintainer-script reload/restart exposes its reboot action before B’s protective drop-in exists. A service failure can reboot the host without approval.
>
> This requires neither hostile package code nor an external writer. A perfectly faithful parser still accepts the final configuration. Repeating that check immediately before apt, or checking after apt finishes, does not close the interval.
>
> **Suggested fix:** Require safety throughout the transaction, including intermediate old/new configurations and removed unit files or drop-ins. Conservatively refuse transactions whose intermediate safety cannot be established; a candidate protective override must not justify allowing an unsafe earlier state. Apply this to upgrade, repair and restore. Add a Task 27/32 synthetic transaction with safe initial and final configurations but an unsafe intermediate configuration, and require refusal before mutation.
>
> The response at `update-desk/docs/reviews/astra-p117.md:101` also overstates the result when it says activation timing no longer matters.
>
> **Non-blocking implementation notes:**
>
> - Correct “only the claimed branch” writes *cancelled before start*: cancellation also creates that state for an unknown id. The specified behavior is otherwise coherent.
> - Task 27 should make launch submission semantics explicit and exercise immediate startup failure alongside cancellation.
> - Parser fidelity and concurrent external drop-in changes remain disclosed residual risks. Differential testing provides evidence for tested configurations; P118-C1 is separate from those limits.
>
> M8’s declared dependencies still hold. Task 27’s real-system tests remain deferred validation in Task 32, not a forward implementation dependency. Task 32 remains repeatable by design through VM reset, separate `udpi-wt-*` fixtures, baseline restoration and fixture re-reading. Private environment bindings, keys, raw reports and screenshots remain outside Git.
>
> No private material was found in the diff or the new P117 review record. `git diff --check b362d96..704c3b7` passed; the worktree remained clean.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime or deployment tests were run.**

---

## Part 2 — Responses (Opus 5.5)

The finding is accepted, with the overstatement it names.

| Finding | Response | Where |
|---|---|---|
| P118-C1 Intermediate configurations | The check no longer judges the final configuration. It now covers every file that can shape an affected unit during the transaction: the unit files and drop-ins of both the installed and the downloaded versions of each effect-set package (including files a version removes), and every unowned file now on the unit's search path (full overrides, drop-ins and masks, for the unit, its template, its dash-prefix parents and its type). **Each file must be safe on its own**: it sets none of the four actions to anything but `none` or empty, and adds no dependency on the reboot targets or on an unsafe unit outside the set. Then every mix of old, new and absent files is safe, whatever order apt unpacks and configures in. A file unsafe alone refuses the change even when another file would override it; a protective override never counts. It applies to `apt-upgrade`, `apt-repair` and the apt restore, before anything is installed. Astra's counterexample becomes the vm test `unsafe_intermediate_transaction_refused_before_mutation` (`udpi-wt-order-a` and `udpi-wt-order-b`, with `Pre-Depends`), plus root-ns tests for a protective drop-in, a protective drop-in removed by the new version, and an unsafe `/etc` override. | DESIGN 14.2 step 7, 14.4 *Units an apt change brings in*, 14.12; PLAN Tasks 27, 32 |

**Non-blocking notes Astra listed**

| Item | Response | Where |
|---|---|---|
| Who writes *cancelled before start* | Corrected: only `cancel` writes it, by creating the file for an unknown id or in the *claimed* branch. | DESIGN 14.4 |
| Launch submission and immediate failure | Task 27 now states that `systemd-run` returns once the start job has completed and that a start failing at once still runs `record-result`, with a vm test for it. | PLAN Task 27 |
| Parser fidelity and outside writers | Stated as evidence, not proof: the differential test covers the configurations tested. A file another process writes between check and install stays outside the guarantee. | DESIGN 14.4 honest limit |

### Notes

- **The P117 record overstated the result.** Its response to P117-C3 said
  activation timing no longer matters. That held only for the final
  configuration; P118-C1 showed the intermediate states. The record stays as
  history; with each file safe alone, timing and order no longer matter for
  the files the check covers.
- **Cost of the rule:** a package that ships a reboot action and relies on
  another file to cancel it is refused, and its item is updated by hand. This
  is rare and errs toward safety. It narrows designer's addition 6 rather
  than adding a rule; the additions stay at seven.

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
