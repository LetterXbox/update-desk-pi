# GPT-6 Astra review P147: Task 27 Part B, the output redesign

- **Review:** GPT-6 Astra, round P147 (2026-11-02), in its own worktree,
  of `git diff 144b2dd..5c1ebf4`: the fixes for review P146 of PLAN M8
  Task 27 Part B, which replaced the wrapper's output design (append-only
  output, desk-chosen offsets, redaction of the whole stream from byte 0).
  The review checked the implementation against the guarantee stated in
  DESIGN 14.4 and 9.4. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required**, with two findings (P147-C1, C2) and a
  non-blocking note. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`5c1ebf4`.

---

## Part 1 — Review text (P147)

> **CHANGES REQUIRED**
>
> 1. **P147-C1 — Medium — `update-desk/crates/ud-adapters/src/root_output.rs:214`; `update-desk/crates/ud-adapters/tests/root_output.rs:50`**
>
>    The base64 case does not meet the stated “no byte” guarantee. Using the tests’ saved `KEY`, accept `base64(KEY)` followed by 900 ordinary characters. The existing matcher keeps only the first `floor(32 × 8 / 6) = 42` base64 characters (`ud-core/src/redact.rs:69`). The final data character, `E`, remains visible: the encoded key becomes `[REDACTED]E=`. The following text puts it outside the holdback. This is ordinary base64 in a continuous, accepted stream.
>
>    The new tests miss this because `hidden()` checks for fragments of 6–12 characters, not individual surviving source positions.
>
>    **Suggested fix:** conservatively mask base64 boundary characters carrying secret bits, including boundaries mixed with surrounding input. Strengthen the tests to assert the complete expected redacted span, including single-character leftovers.
>
> 2. **P147-C2 — Medium — `update-desk/crates/ud-adapters/src/root_output.rs:208`**
>
>    Discontinuity freezes the received bytes, but not what can subsequently become visible. Every `render()` constructs a fresh redactor using the current matcher generations.
>
>    A concrete sequence: accept ordinary text ending in a saved-key prefix; render it with that prefix withheld; mark the log discontinuous through a missing output answer; retire the matcher and let its ten-minute retention expire without a `KeyUse`. Rendering again releases the previously withheld prefix because the holdback has disappeared. No additional output was accepted. `OutputLog` neither retains the matcher nor freezes the sanitized display.
>
>    This violates “after any discontinuity nothing further is shown” and the permanent masking of unresolved prefixes.
>
>    **Suggested fix:** preserve the sanitized display and withheld boundary after discontinuity, permitting only further masking. Retain any matcher generations needed while raw output remains renderable. Add a controlled-clock retirement case.
>
> Non-blocking note:
>
> - **Low — `update-desk/crates/ud-adapters/src/root_output.rs:199`:** exactly 1 MiB does not set `capped`; polling continues until a reply reports more than 1 MiB. Set the flag upon reaching the cap, or document this distinction.
>
> Otherwise, the signed offsets, overlap and length checks, append properties, silent `record-result`, and removal of raw output from returned replies look sound. `ud-core` matches its pre-P145 state, with no remaining code dependency on `redact_window`. The tests exercise production paths through `OutputLog`, the client, and the wrapper with recording stubs; I found no new flakiness by inspection. No unsafe systemd-floor change or private operational material was found.
>
> This review was **read-only**: no files edited, created, or committed; no compilation, tests, network requests, or prohibited-directory reads.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted.

| Finding | Response | Where |
|---|---|---|
| P147-C1 Base64 boundary characters | Fixed in the ud-core redactor, so every redaction in the desk benefits. Each base64 form now also records the characters next to it that carry some of the key's bits: the mixed character before it at alignments 1 and 2, the partial character after it, and up to two `=` that follow directly. A match covers all of them, so `base64(KEY)` followed by text renders as `[REDACTED]` with nothing left over. `L`, the stream holdback, grows by those four characters in their longest escaped form, so a stream cannot show a boundary character before its form arrives. A widened match that ends inside a multibyte character is extended to the character boundary. A new ud-core test asserts the exact redacted text for many layouts, both as a whole text and as a stream in 5-byte pieces: keys of 32, 31 and 30 bytes; 0, 1, 2 and 5 bytes before the key and 0–3 after it; standard and URL-safe base64. A second test covers a boundary inside a multibyte character. The output-log tests now assert that every rendering is a prefix of the exact expected redaction, for every form and 32 base64 variants, which catches a single leftover character. | `ud-core/src/redact.rs`, `ud-core/tests/redact.rs`, `ud-adapters/tests/root_output.rs`, DESIGN 9.4 |
| P147-C2 Rendering after discontinuity | `OutputLog` now owns its redactor, and `render()` takes no argument. It holds a `KeyUse` on every redactor generation through a new `Redactor::hold_all`, refreshed at every answer and render, so no key it once hid is dropped while its raw output can still be rendered. Once the log turns discontinuous or capped, it freezes what it showed at that moment, withheld count included. Later renders can only mask further, for example for a key saved afterwards. A controlled-clock test retires the key and advances past `RETIRED_FOR`. Neither a continuous nor a frozen log shows the prefix, and the generation is dropped once the logs are. Another test shows a frozen display masking a key saved later. | `ud-adapters/src/root_output.rs`, `ud-core/src/redact.rs`, tests |
| Note: cap at exactly 1 MiB | `capped` is set as soon as 1 MiB is held. Test `capped_at_exactly_the_desk_total`. | `ud-adapters/src/root_output.rs`, tests |

### Notes

- No new designer's calls. The holdback grows by 24 characters for each
  saved key, since every key has base64 forms; that follows from the fix.
- DESIGN 9.4 and the 14.4 *Output* section describe the boundary characters
  and the frozen display. PLAN Task 27 gains a P147 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1454 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 26 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
