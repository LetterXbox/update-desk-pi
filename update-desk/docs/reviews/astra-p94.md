# GPT-6 Astra review P94: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P94 (2026-10-29), in its own worktree,
  of `git diff 84729b4..a7bc5e1 -- update-desk/docs`, read with the
  whole design. That range holds the responses to P93 (commit a7bc5e1).
- **Verdict:** **accepted**, with two Low, nonblocking findings. P93-C1,
  C2 and C3 were judged resolved. No remaining design blocker prevents
  Task 21b's durable-state and proxy work, Task 21d or Task 21c, in that
  order. The code-review and deployment gates remain. No private detail
  was found. The owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 5.7 and PLAN Task 21b and records the acceptance.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P94)

> **ACCEPTED** — with two Low, nonblocking findings.
>
> Reviewed `84729b4..a7bc5e1` with the complete DESIGN.md, PLAN.md and REQUIREMENTS.md.
>
> | P93 finding | Judgment | Reason |
> |---|---|---|
> | C1 | Resolved | Explicit `sqlite3_close`, registration retained on failure, and process-lifetime retention after an unsuccessful explicit close address deferred cleanup. Failed-open reservations remain registered through cleanup, then release. This conclusion relies on the disclosed rusqlite behavior; dependency sources were unavailable. |
> | C2 | Resolved | Trusted destination permissions and ancestors exclude substitution by other accounts. Held descriptors and `/proc/self/fd` publication bind the linked inode. The filesystem allowlist, sync-error handling and qualified durability replace the unsupported “any filesystem” claim. |
> | C3 | Resolved | Tests distinguish pre-link absence from post-link flagged publication. Protected requests receive 401 before Origin checks; only exact GET/HEAD asset requests are exempt. Pass-through fetch metadata remains optional but validated when present. |
>
> 1. **P94-C1 — Low — DESIGN 5.7, backup steps 5–6 and failures; PLAN `backup_publishes_the_validated_inode`.**
>
>    “If the private name stops naming the kept file at step 5 or 6, nothing is published” is stronger than separate identity checks and `linkat()` can guarantee. A replacement after the last check can still leave the original inode available for descriptor-based publication. Likewise, before/after pathname checks are not atomic proof of which inode an immutable reopen inspected against hostile same-user replacement.
>
>    This does **not** reopen P93’s other-account vulnerability: destination trust excludes that actor, and hostile same-UID code is already outside scope.
>
>    **Fix:** scope refusal to interference detected before publication; describe post-link interference as potentially leaving a flagged published copy. Preserve identity-aware cleanup. The planned substitution test establishes detection at its failpoint, not descriptor-based publication itself; additionally observe the actual `linkat` operands and resulting inode, or test substitution after the final pre-link check under the qualified guarantee.
>
> 2. **P94-C2 — Low — DESIGN 5.7, backup step 4; PLAN Task 21b, `backup_file_sync_failure_publishes_nothing`.**
>
>    Step 4 directly fsyncs the retained file descriptor. The specified SQLite `xSync` fault layer does not intercept that call, and the separate hook covers directory fsyncs. Consequently, injecting only those faults cannot establish handling of failure at the final file fsync.
>
>    **Fix:** provide a test hook for that direct file-sync operation. Assert that the hook was reached, its failure prevents publication, and cleanup follows the stated policy. Also limit “Each failure is refused before anything is copied” to destination preflight failures; later sync failures necessarily occur after copying.
>
> The close source check is enforceable as a regression tripwire, **not proof of ownership**. Its implementation should cover prepare-function variants and narrowly identify test-only raw-handle exceptions. Borrowing supports normal lifecycle ordering; retained registration on `SQLITE_BUSY` supplies the defensive backstop. The planned busy-close and failed-open tests are appropriate.
>
> The filesystem list does not prove storage honors acknowledged syncs; the durability qualification correctly recognizes that limit. Crash-leftover reporting and no-replacement publication are consistent. VM stage A remains guest-crash evidence, not power-loss proof. All newly listed tests remain prospective, not executed evidence.
>
> **No remaining substantive design blocker prevents starting Task 21b’s durable-state or proxy work, Task 21d, or Task 21c in the planned order.** Address the two Low findings during implementation. Existing code-review and deployment gates remain. I have neither selected nor endorsed Q1–Q6.
>
> No concrete private hostname, LAN address, account name, deployment-specific header, secret path, credential, catalog identifier or operational count was found in the diff. `git diff --check` passed.
>
> **This review was read-only with no network requests. No files were created, edited or committed.**

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P94-C1 | "Nothing is published" if the name changes was stronger than non-atomic checks can guarantee | Agreed. The refusal now applies to interference found by a check at step 5 or by the last check before the link. A replacement after that last check cannot change what is linked: the link publishes the kept, checked and flagged file, and the other file at the private name is reported, not removed. The text says the name checks detect interference rather than prove its absence, and that only the service user could interfere, which is outside the threat model. The substitution test is renamed `backup_interference_before_link_publishes_nothing`. A new test, `backup_links_the_kept_descriptor`, observes the `linkat()` operands in the system-call log and the published inode, including with a replacement after the last check. | Resolved |
| P94-C2 | The final file fsync is the desk's own call, which neither fault point reached | Agreed. Step 4's fsync of the kept descriptor now takes the same test hook as the directory fsyncs. `backup_file_sync_failure_publishes_nothing` asserts that the hook was reached, nothing was published and the private file was removed. "Each failure is refused before anything is copied" now reads "each of these destination checks", since sync failures come later. | Resolved |

**Implementation notes taken from the review.** The source check against
`sqlite3_close_v2` and raw handles is a regression tripwire, not proof of
ownership. It will cover every `sqlite3_prepare` variant and name each
test-only exception. Every fault test asserts that its hook was reached.

**Mutation notes.** Documents only. PLAN now records the acceptance:
Tasks 21b, 21d and 21c may start, in that order.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, addresses, paths, account names, header names of
a real deployment and catalog identifiers, and none was found.
