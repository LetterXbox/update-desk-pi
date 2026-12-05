# GPT-6 Astra review P149: Task 27 Part B accepted

- **Review:** GPT-6 Astra, round P149 (2026-11-02), in its own worktree,
  of `git diff bfa110c..0198ed5`: the fixes for review P148 of PLAN M8
  Task 27 Part B (the monotone source mask over the received output and
  pinned redaction snapshots). The review checked the implementation
  against the guarantee stated in DESIGN 14.4 and 9.4. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with one non-blocking note (P149-C1). Task 27
  Part B closes; Parts C to E follow. No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `0198ed5`.

---

## Part 1 — Review text (P149)

> **ACCEPTED**
>
> No blocking findings in `git diff bfa110c..0198ed5`. By inspection, the implementation satisfies the stated guarantee and addresses P148-C1 and C2.
>
> Non-blocking note:
>
> 1. **P149-C1 — Low — `update-desk/crates/ud-adapters/src/root_output.rs:371`**\
>    The retirement test exercises production masking and rendering, but artificially releases the guards; it does not exercise a concurrent save/pin interleaving. The separate pin test verifies snapshot isolation and retention sequentially. These tests are deterministic, but should not be described as a controlled concurrency test. Suggested improvement: add a barrier-controlled save/pin regression, or describe the existing coverage as simulated guard loss.
>
> Review conclusions:
>
> - `key_spans` and `redact_keys` use the same `Matching::spans` implementation, including base64 widening, decoded-escape source mapping and character-boundary rounding.
> - The bitset never clears. Withholding incomplete UTF-8 preserves stable decoded positions. Matching the complete source correctly handles newly saved keys across existing markers and the frozen end. Subsequent pattern redaction cannot recover masked source bytes.
> - Positional holdback is sound for saved keys. A larger newly saved key increases holdback before rendering and triggers a full rescan. Earlier disclosure before saving remains the stated exception. The effective frozen end cannot advance.
> - `pin()` captures matching and guards under one lock. Assignment obtains the replacement pin before dropping the previous one, preserving retention without an ownership cycle.
> - Marker-overlap tests cover discontinuity and cap; the frozen-end test covers discontinuity. Streaming tests now flush before `finish()` and check emitted prefixes. No apparent timing flakiness.
> - Span recomputation is **O(B log B)** per render, with linear mask application and rendering, plus generation bookkeeping. The received-byte cap bounds input; lossy UTF-8 can expand decoded text to at most three times its size. No new quadratic scan was found.
> - No private operational material was found in the diff.
>
> This review was **read-only**: no files edited, created or committed; no compilation, tests, network requests or prohibited-directory reads.

---

## Part 2 — Responses (Opus 5.5)

| Note | Response | Where |
|---|---|---|
| P149-C1 Test description | Accepted as a wording correction. The test's own comment already says the log's hold is released outright. The P148 record's C2 row called it an interleaving test; that row is corrected in place, with a marker. A barrier-controlled save and pin test is not added: the monotone mask is the guarantee, and the pin is defence in depth. | `docs/reviews/astra-p148.md` |

### Notes

- Task 27 Part B is complete as reviewed in P145 to P149: the `ud-root`
  wrapper core, the desk's request keys, signer and client, and the
  output design. Its designer's calls, listed in DESIGN 14.4 "As built
  (Part B)", await the owner's confirmation.
- No code changed in this commit.

### Verification

Unchanged since the P148 responses: fmt clean, clippy clean, 1460 passed,
0 failed, 13 ignored on the build host. A search of this file found no
private host names, addresses, account names, thread ids or local paths.
