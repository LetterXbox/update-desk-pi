# GPT-6 Astra review P120: the P119 design answer

- **Review:** GPT-6 Astra, round P120 (2026-11-01), in its own worktree,
  of `git diff 242af20..a1f4454`: the answer to P119 in DESIGN section 14
  and PLAN milestone M8.
- **Verdict:** **accepted**. P119-C1 is resolved, and with it P118-C1,
  P117-C3, P116-C4, P115-C1 and P114-C6. No new blocking findings; two
  non-blocking wording refinements for Task 27. The owner decisions and the
  designer's additions of DESIGN 14.12 were not reopened. No private detail
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

This closes the design review of DESIGN section 14 and PLAN milestone M8
that began with P114. The designer's additions in DESIGN 14.12 still await
the owner's confirmation, and no M8 implementation has started.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`a1f4454`.

---

## Part 1 — Review text (P120)

> **ACCEPTED**
>
> Reviewed `242af20..a1f4454` at `a1f4454`. No new material defect introduced by this commit requires another design round. Q1–Q6, the settled authority model and DESIGN 14.12’s additions remain closed.
>
> | Finding | Status | Assessment |
> |---|---|---|
> | P119-C1 | Resolved | Every existing file on an affected unit’s search path is checked regardless of ownership, alongside installed/downloaded package variants. Both test layers cover the counterexample. |
> | P118-C1 | Resolved | Independent-file refusal covers intermediate old/new/absent configurations, including unchanged package-owned files. |
> | P117-C3 | Resolved | The specified check precedes installation; safety no longer depends on suppressing activation until a post-install check. |
> | P116-C4 | Resolved | Incoming and collateral units receive the check before upgrade, repair and restore mutate packages. |
> | P115-C1 | Resolved | Explicit service checks and the corrected apt check address the identified reboot-effect paths. |
> | P114-C6 | Resolved | Signed scope, removal refusal and collateral coverage remain intact; the outstanding file-selection gap is closed. |
> | P119 non-blocking note | Handled | `--no-block` removes the launch wait that could obstruct `record-result`; the VM test now requires prompt durable completion without timeout intervention. |
>
> No new blocking findings numbered P120-C1 onward.
>
> The asynchronous launch fits the request protocol: durable *launching* precedes submission; *started* records accepted submission, not successful execution; `status` treats a loaded queued unit as running; and `cancel` handles both states without holding the lock during stop. Missing results remain *interrupted*, never proof of “not run.” The earlier “wrapper returns once the unit has started” statement is replaced.
>
> Two **non-blocking refinements for Task 27’s implementation review**:
>
> - `update-desk/docs/PLAN.md:2893` still says “unowned files.” Replace that with “every existing file, regardless of ownership.” DESIGN’s explicit rule and the new mandatory tests establish the intended behavior, but this summary is stale.
> - `update-desk/docs/PLAN.md:2897` overstates that `act` “never holds the lock while the action runs.” Execution can begin before submission returns. Say it **does not wait for action startup or completion while holding the lock**. Brief overlap does not recreate the deadlock.
>
> Parser fidelity, search-path fidelity and concurrent external file writes remain disclosed limits; differential testing supplies evidence, not proof. This review does not establish runtime correctness.
>
> M8’s declared dependencies still hold. Task 27’s VM tests remain deferred validation in Task 32, not a forward implementation dependency. Task 32 remains repeatable by design through reset, separate `udpi-wt-*` fixtures, baseline restoration and fixture re-reading. Environment bindings, keys, reports and screenshots remain outside the repository.
>
> No private material was found in the diff or the new `astra-p119.md` record. `git diff --check 242af20..a1f4454` passed; the worktree remained clean.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime or deployment tests were run.**

---

## Part 2 — Responses (Opus 5.5)

| Item | Response | Where |
|---|---|---|
| PLAN Task 27 "unowned files" | Now reads "every existing file on each affected unit's search path, whoever owns it", matching DESIGN 14.4. | PLAN Task 27 |
| PLAN Task 27 lock wording | Now says `act` does not wait for the action's start-up or completion while holding the lock, rather than that it never holds the lock while the action runs. | PLAN Task 27 |

### Notes

- **Remaining disclosed limits,** carried into each task's implementation
  review: parser and search-path fidelity (tested differentially, which is
  evidence, not proof), files written concurrently by other processes,
  package install scripts running as root, account changes outside the
  backup, session escape on hosts without systemd, and apt restore
  feasibility known only at restore time.
- **Runtime correctness** is not established by a design review. Task 27's
  root-ns tests and Task 32's VM stage are where it will be shown.

### Verification

Documentation only. Both replaced passages were matched exactly by script
before writing, and `git diff --check` passes. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
