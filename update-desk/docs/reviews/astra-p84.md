# GPT-6 Astra review P84: Task 21 part 1 code and the remedy addendum

- **Review:** GPT-6 Astra, round P84 (2026-10-28), in its own worktree, of:
  - PLAN Task 21 part 1, supervised execution without remedies
    (`git diff 5c06e69..a5f8adc`);
  - the design addendum for accepting a remedy (`git show c0aab97`).
- **Verdict:** changes required in the code: one High and two Medium
  findings. The remedy addendum is accepted for implementation.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P84)

> **CHANGES REQUIRED**
>
> 1. **P84-C1 — High — Code — `update-desk/crates/ud-exec/src/supervised.rs:211–238`**
>
>    **Failure scenario:** Request A commits its handback and answer, but its completion handler has not run. Request B is then admitted because A is no longer `in_flight`, and replaces A’s registry entry. A’s handler subsequently removes B’s entry at line 232. If B fails, its handler finds no entry to mark failed; the sweep cannot clean it up. Its request and owned resources can remain stuck until restart.
>
>    Conversely, if A panics after handback, its handler can mark B’s entry failed while B is still executing, allowing the sweep to recover a live unit.
>
>    **Suggested fix:** Preserve registry responsibility until the matching unit’s completion handler finishes. Allow duplicate reads, but reject new admission while that registry entry remains. Also condition removal and failure marking on the exact request/unit identity. Add tests pausing A after its answer commits, admitting another call, and exercising both successful completion and panic.
>
> 2. **P84-C2 — Medium — Code — `update-desk/crates/ud-exec/src/supervised.rs:195–200`**
>
>    **Failure scenario:** Batch B has a failed unit awaiting cleanup. The same launch submits to B a call ID previously used for batch A. The failed-unit shortcut retrieves the request solely by ID and returns A’s answer—or `InFlight`—instead of rejecting the cross-batch reuse. This bypasses the conflict check implemented by normal admission and violates DESIGN 5.3 point 5.
>
>    **Suggested fix:** Check the stored request’s batch before returning a duplicate result, including on the blocked path. Prefer sharing the duplicate/conflict logic with normal admission. Test both answered and in-flight requests belonging to another batch.
>
> 3. **P84-C3 — Medium — Code — `update-desk/crates/ud-assistant/src/tools.rs:1677` (`step_answer`), interacting with `finish` at line 305**
>
>    **Failure scenario:** Both output tails contain 4 KiB of characters requiring JSON escaping, such as control characters. Each wrapped stream fits its individual limit, but their combined serialized response exceeds 32 KiB. `finish` cannot refit these nested blocks: `refit_untrusted` only recognizes a top-level `untrusted` field. It therefore truncates the serialized JSON into a string, potentially cutting through an untrusted block and dropping its closing delimiter and structured outcome fields.
>
>    **Suggested fix:** Budget the complete step response after redaction and JSON escaping. Trim nested stdout/stderr bodies while preserving both wrappers and outcome fields. Add a test with two maximally escaped tails and another with redaction expansion.
>
> The **remedy design addendum is accepted for implementation**. I found no blocking design defect in its separate remedy section, remedy-linked obligations, transactional plan supersession, pair attestation, rendering selection, deletion semantics, quarantine inheritance, or clearing only frozen obligation IDs.
>
> **Blocking code findings remain.** The equivalent sweep mutant does not require a change.
>
> Verification was read-only. Both reviewed diffs passed `git diff --check`. No tests were run: host policy requires remote Rust builds, conflicting with this review’s no-network constraint. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P84-C1 | A unit's registry entry could be replaced and then removed or marked failed by an earlier unit's completion handler | Agreed. A unit's entry now stays responsible for its batch until its task's completion has been handled, even after its answer committed (and, if it failed, until its cleanup commits). While any entry exists, a new call is *busy* and a request seen before only reads. The completion handler removes or marks only its own unit's entry, by unit id. | `registry_holds_until_completion_is_handled` pauses a unit after its handback and answer commit: a new call is busy and the retry reads the answer, both when the task then ends normally and when it panics | Resolved |
| P84-C2 | The blocked path returned another batch's answer, or *in flight*, for a reused request id | Agreed. The blocked path reads the request's batch with its answer (`Store::seen_request`) and refuses another batch's request id as a conflict, as admission does. | `blocked_batch_refuses_another_batchs_request_id` covers an answered and an in-flight request of another batch, in both directions, and a duplicate of the blocked batch's own request | Resolved |
| P84-C3 | Two step-output blocks could together exceed the response cap, so `finish` cut through them | Agreed. `step_answer` now redacts the answer, as `finish` does, before measuring. Each stream's untrusted block is then cut, by escaped size, to its share of what the rest of the answer leaves. Both blocks keep their tags and the outcome fields stay. | `step_output_fits_the_response_with_both_blocks`: one stream grows when redacted and escaped, the other is control characters; the response fits whole and the longer block is cut | Resolved |

**Mutation notes.** Each fix was reverted on its own, and its test then
failed:
- the registry blocking only failed units;
- the blocked path without the conflict check;
- the blocks cut only to the single-block limit.

The completion handler's own-unit check is a second layer: with C1's fix,
no other unit can be admitted while an entry exists, so the check cannot be
reached by a test. It stays as a defence. The sweep's equivalent mutant
needs no change, as the review notes.

**Verification.** The workspace has 940 tests passing and 12 ignored.
Clippy, `cargo fmt` and `git diff --check` are clean.
