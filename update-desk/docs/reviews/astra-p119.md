# GPT-6 Astra review P119: the P118 design answer

- **Review:** GPT-6 Astra, round P119 (2026-11-01), in its own worktree,
  of `git diff 704c3b7..242af20`: the answer to P118 in DESIGN section 14
  and PLAN milestone M8.
- **Verdict:** **changes required**. P118-C1 is partly resolved; one new
  finding (P119-C1) holds it and the rows behind it open (P117-C3, P116-C4,
  P115-C1, P114-C6). The P118 non-blocking notes were handled. The owner
  decisions and the designer's additions of DESIGN 14.12 were not
  reopened. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`242af20`.

---

## Part 1 — Review text (P119)

> **CHANGES REQUIRED**
>
> Reviewed `704c3b7..242af20` at `242af20`. One material gap remains. Q1–Q6, the settled authority model and the designer’s additions were not reopened.
>
> | Finding | Status | Assessment |
> |---|---|---|
> | P118-C1 | Partly resolved | The original intermediate-order counterexample is refused, but the file selection omits unchanged package-owned files. See P119-C1. |
> | P117-C3 | Partly resolved | Checking before installation addresses activation timing only when all relevant files are covered. |
> | P116-C4 | Partly resolved | Upgrade, repair and restore receive the check, but its inputs remain incomplete. |
> | P115-C1 | Partly resolved | Explicit service checks remain sound; apt can still expose an unchecked reboot action. |
> | P114-C6 | Partly resolved | Signed scope and removal refusal remain addressed; the apt reboot boundary remains incomplete. |
> | P118 non-blocking notes | Handled | Cancellation wording corrected; launch semantics and immediate-failure test added; differential testing correctly described as evidence rather than proof. |
>
> **P119-C1 — High — Files owned by unchanged packages are excluded from the safety check.**
>
> Locations: `update-desk/docs/DESIGN.md:5628`, `update-desk/docs/PLAN.md:2893`.
>
> The check includes files shipped by effect-set packages and unowned files. It excludes files owned by installed packages outside that set, even when those files configure an affected unit.
>
> A concrete counterexample:
>
> 1. Unchanged package C owns `example.service`, containing `FailureAction=reboot`.
> 2. Package B owns a `/usr/lib/systemd/system/example.service.d/` drop-in setting `FailureAction=none`. The installed effective configuration is safe.
> 3. B’s upgrade removes that drop-in. C is unchanged and therefore outside the effect set.
> 4. `example.service` is affected, but C’s unsafe unit file is excluded. B’s old protective drop-in passes the file-by-file check; its absence adds nothing to inspect.
> 5. After a normal reload, activation and failure can reboot the host before the post-install check.
>
> The outside-unit dependency check does not close this: `example.service` is itself inside the affected set. This requires neither hostile package code nor a concurrent external writer. A faithful parser following the specified selection still misses it.
>
> **Suggested fix:** Include every existing file on each affected unit’s search path **regardless of package ownership**, alongside the old/new file variants from effect-set packages. Apply the same independent-file refusal rule to all of them. Add a Task 27/32 fixture where an unchanged package owns the unsafe base unit and an upgraded package removes its protective drop-in; require refusal before mutation.
>
> The response’s claim that it covers “every file that can shape an affected unit” at `update-desk/docs/reviews/astra-p118.md:79` also needs correction.
>
> M8’s declared dependencies still hold. Task 27’s VM tests remain deferred validation in Task 32, not a forward implementation dependency. Task 32 remains repeatable by design through reset, separate `udpi-wt-*` packages, baseline restoration and fixture re-reading. Environment bindings, keys, raw reports and screenshots remain outside the repository.
>
> Non-blocking implementation note: Task 27’s immediate-start-failure test should verify prompt completion and durable results without a timeout breaking a request-lock wait.
>
> No private material was found in the diff or new P118 review record. `git diff --check` passed, and the worktree remained clean.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime or deployment tests were run.**

---

## Part 2 — Responses (Opus 5.5)

The finding is accepted, with the overstatement it names.

| Finding | Response | Where |
|---|---|---|
| P119-C1 Unchanged packages' files | The files checked are now every file on an affected unit's search path that exists on disk, **whoever owns it**, together with the old and new files of the effect-set packages. A unit file owned by a package outside the effect set is checked like any other, so a removed protective drop-in can no longer leave an unchecked unsafe unit in force. The file-by-file rule is unchanged. Astra's counterexample becomes the vm test `unchanged_package_unit_exposed_by_removed_drop_in_refused` (`udpi-wt-base`, `udpi-wt-guard`), with a root-ns twin. | DESIGN 14.4 *Units an apt change brings in*; PLAN Tasks 27, 32 |

**Non-blocking note Astra listed**

| Item | Response | Where |
|---|---|---|
| Immediate start failure and the lock | The note exposed a real ordering: without `--no-block`, `systemd-run` waits for the start job while `act` holds the request lock, and a start that fails at once needs that lock for `record-result`. Root units are now started with `--no-block`: `systemd-run` returns once the unit exists and its start job is queued, so `act` holds the lock only that long. The test is now `immediate_start_failure_records_result_promptly`, requiring a durable result well before any lock wait or stop timeout. | DESIGN 14.4; PLAN Task 27 |

### Notes

- **The P118 record overstated the selection.** Its response said the check
  covered every file that can shape an affected unit; it omitted files owned
  by unchanged packages. The record stays as history; this commit makes the
  statement true for the files on the search path.
- **Cost:** an update that touches a unit whose unchanged base file carries a
  reboot action is refused, even if a drop-in cancels it today. That errs
  toward safety, within designer's addition 6; the additions stay at seven.

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
