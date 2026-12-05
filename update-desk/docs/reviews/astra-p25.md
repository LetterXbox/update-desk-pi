# GPT-6 Astra review P25: findings and responses

- **Review:** GPT-6 Astra, round P25 (2026-10-26), of the P24 fixes to
  Task 13 (secret store and redactor), range `86f6f6f..d173bf8`, in its
  own worktree.
- **Verdict:** changes required: 5 Important (C1–C5). P24-C3, C5–C13
  resolved; C1, C2 and C4 partially (the remainders are P25-C1 to C4).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. A link to the reviewer's scratch is
removed; nothing else is changed.

---

## Part 1 — Review text (P25)

> **P25: changes required — Critical: 0 / Important: 5 / Minor: 0.**
>
> Reviewed `86f6f6f..d173bf8`. All reproductions used synthetic keys.
>
> **Dispositions of P24-C1..C13**
>
> - **C1 — Partially resolved.** Original streaming-JSON reproduction passes; escaped base64 still leaks through streaming (P25-C1).
> - **C2 — Partially resolved.** Original mixed-encoding reproductions pass; valid JSON containing literal percent sequences can evade detection (P25-C2).
> - **C3 — Resolved.** JSON object names receive the same matching as values.
> - **C4 — Partially resolved.** Original transport-error reproduction passes; quiescence and verification observations retain bypasses (P25-C3/C4).
> - **C5 — Resolved for the reported race.** Swapping the directory after descriptor validation cannot redirect the write. Directory-loss classification remains defective (P25-C5).
> - **C6 — Resolved.** Injected temporary-unlink failures return errors; recovery removes leftovers after cleanup failure and simulated crash.
> - **C7 — Resolved.** Cross-backend replacement deletes from the recorded old backend; unavailable backends remain pending.
> - **C8 — Resolved.** A noncommitting hook produces an error and preserves the old key.
> - **C9 — Resolved.** Retirement uses monotonic time; original clock-jump reproduction passes.
> - **C10 — Resolved for both demonstrated bypasses.** Both compiling accessor mutations now fail the tripwire.
> - **C11 — Resolved.** Generic patterns no longer count as saved keys.
> - **C12 — Resolved for the reported ownership gaps.** `finish` retains zeroizing ownership; matcher intermediates are wrapped. This is source inspection, not heap-forensics verification.
> - **C13 — Resolved at the supported interface.** Atomic `add` replaces get-then-set; concurrent fake-backend testing passes. No OS backend is enabled, consistent with decision 17.
>
> **P25-C1 — Important — Holdback excludes escaped base64 matcher forms**
>
> Location: `update-desk/crates/ud-core/src/redact.rs:84`, `:440`.
>
> `longest` accounts for encodings of the original key, but the decoded view also matches base64 forms. Those forms can require more source characters.
>
> For `ab9/x+Yz_Q7~kL2mN4pR`, holdback is **119** characters. A matching base64 fragment encoded as `\uXXXX` requires **156** source characters. Streaming one character at a time releases the entire escaped base64 credential unchanged; whole-text redaction removes it.
>
> Evidence: `escaped_base64_stream_agrees` fails at chunk size 1.
>
> Suggested fix: derive the bound from **every accepted matcher form**, including its longest accepted encoding. Add escaped-base64 tests across alphabets, alignments, Unicode keys and chunk boundaries.
>
> **P25-C2 — Important — Combined decoding misses valid JSON representations**
>
> Location: `update-desk/crates/ud-core/src/redact.rs:156`, `:275`.
>
> The decoder always interprets `%XX`, including inside JSON strings where percent sequences are literal data.
>
> Saved key:
>
> ```text
> ab%61/x+Yz_Q7~kL2mN4pR
> ```
>
> Valid JSON containing that exact key:
>
> ```json
> {"error":"ab%61\/x+Yz_Q7~kL2mN4pR"}
> ```
>
> The raw view misses the escaped slash. The decoded view incorrectly changes `%61` into `a`, so it also misses. `contains_secret` returns false and redaction preserves the credential.
>
> Evidence: `json_preserves_literal_percent_sequences` independently verifies the JSON value equals the key, then fails detection.
>
> Suggested fix: preserve valid JSON-only and URL-only interpretations alongside mixed decoding. Add literal escape-looking sequences within saved keys to the regression matrix.
>
> **P25-C3 — Important — Quiescence bypasses redaction at the web boundary**
>
> Locations: `update-desk/crates/ud-web/src/routes/batches.rs:181`; `update-desk/crates/ud-exec/src/resources.rs:122`.
>
> The web route supplies an identity redactor. Consequently, transport-error secrets reach persistence. Separately, `check_quiescence` returns the original detail even when its caller supplies a functioning redactor; the route places that detail directly in JSON.
>
> Evidence: `quiescence_return_must_be_scrubbed` confirms persistence is scrubbed with a real redactor, but receives:
>
> ```text
> the check could not run: could not connect: synthetic-quiescence-secret
> ```
>
> Suggested fix: use the state’s shared redactor and return the same sanitized detail that is persisted. Test both stored events and HTTP response content.
>
> **P25-C4 — Important — Verification observations persist unsanitized values**
>
> Location: `update-desk/crates/ud-exec/src/lib.rs:393`.
>
> `record_verification` copies parsed versions and observed paths directly into `NewObservation`, bypassing `Scrubbed`.
>
> Evidence: `verification_observation_must_be_scrubbed` returns a synthetic probe version of `1.1.0+synthetic-observation-secret`. The item detail is sanitized, but the published SQLite observation retains the complete saved secret.
>
> Suggested fix: cover observation persistence and presentation explicitly. For structured evidence used in comparisons, reject or mark contaminated values unavailable rather than treating a substituted `[REDACTED]` value as valid version/path evidence.
>
> **P25-C5 — Important — Missing store directory becomes successful deletion**
>
> Locations: `update-desk/crates/ud-secrets/src/file.rs:35`, `:87`; `update-desk/crates/ud-secrets/src/ops.rs:225`.
>
> `ENOENT` while opening the **store directory** becomes `NotFound`, the same result as an absent credential. Journal deletion treats it as success.
>
> Evidence: `missing_directory_is_not_missing_key` saves a key, renames the directory, then calls journal deletion. Deletion returns success and records `Done`, although the original credential file remains intact in the renamed directory.
>
> Suggested fix: distinguish unavailable store roots from absent slots. Preserve directory identity where appropriate; do not mark cleanup complete when the recorded store cannot be accessed.
>
> **Encoding scope and stream agreement**
>
> - Single-layer mixed percent/JSON encodings, valid UTF-8, surrogate pairs and four-byte characters are in scope. The direct-key bound is sufficient for those representations; the accepted base64 forms invalidate the overall bound.
> - `%2561` requires another decoding pass to become `a`. Recursive encoding is not explicitly required by DESIGN 9.4; it remains unsupported.
> - Two backslashes before `u0061` represent literal `\u0061` after JSON decoding, not `a`. Three backslashes allow the final Unicode escape; the tested parity behaved accordingly.
> - Overlong/invalid UTF-8 and lone surrogates are not valid equivalent Unicode representations.
> - HTML entities are outside the specified forms.
> - Form-urlencoded `+`-as-space is outside the specified decoder, and normalized API keys reject spaces. Literal `+` and `%2B` are covered.
>
> Original all-boundary tests, additional Unicode cases and **1,200 deterministic randomized encoding/partition cases** passed. These do not establish agreement for every possible input: P25-C1 is a counterexample. Generic-pattern stream/whole agreement is explicitly best effort.
>
> **Other satisfactory findings and limits**
>
> - Descriptor fault injection confirmed writes remained in the original checked directory.
> - Temporary-only deletion succeeds; repeating it returns `NotFound`. Crash recovery removes the temporary plaintext.
> - Journal recovery is idempotent under its documented startup/sequential usage. Concurrent reconciliation with active writes was not established.
> - The scanner handled tested raw strings, escaped character literals, nested functions, macro bodies, raw identifiers and trait default methods. It remains a lexical tripwire, not macro-expansion analysis.
> - Multiline tracing events and both Debug/Display fields passed through the log writer and were sanitized. Default panic output and direct `println!`/`eprintln!` bypass it. Current direct output includes intentional setup-link printing and startup/CLI errors; the writer does not establish universal process-output coverage.
> - Hash arguments are not scrubbed by `Scrubbed`; step-evidence hashes are calculated after output redaction. I found no hash-validation break from over-redaction.
> - The child stdin handshake now establishes emission after replacement.
>
> For an **unoptimized debug build**, three synthetic 8 MiB runs measured approximately **604–605 ms whole-text** and **924–926 ms streamed in 8 KiB chunks**, with **150 MiB peak process RSS**. This is a bounded smoke measurement, not a production throughput claim. The per-byte source-span vector contributes substantial memory overhead.
>
> **Verification**
>
> Commands used `PATH=$HOME/.cargo/bin:$PATH` and Cargo `--offline --locked -j 4`.
>
> - `cargo test --workspace`: **509 passed, 2 ignored**.
> - Original P24 core reproductions: **9 passed**; original executor reproduction: **1 passed**.
> - New regression assertions reproduced all five findings.
> - Ten safeguard-removal mutations: **all detected by failing test assertions**, including both P24 tripwire bypasses.
> - Restored-source focused tests: **35 passed**.
> - `cargo check --workspace`, `cargo fmt --all --check`, and Git diff checks passed.
>
> Removed approximately **4.4 GiB** of build output.
>
> I did not verify a real OS keyring, non-Linux behavior, actual power-loss durability, release-build performance or the future SQLite configuration transaction.
>
> **Constraint deviation:** the full workspace suite exercised localhost HTTP fixtures. I should have excluded those under your no-network rule. No external services, real-host SSH, prohibited-directory reads, model inference, commits or pushes were used.
>
> Final integrity: branch `t3/review-p25-secret-redaction`, HEAD `d173bf824f0a41d4bf862e8b406e038f675fce2f`, **clean**, with no tracked-file changes.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P25-C1 | Holdback excluded escaped base64 forms | `L` is now the longest encoding of **every** matched form (raw and base64), each character at its longest escape. | `escaped_base64_stream_agrees` (both alphabets, four user prefixes, a non-ASCII key, one character per chunk). | Resolved |
| P25-C2 | Mixed decoding missed JSON-only and URL-only readings | Three decoded views besides the text as written: JSON escapes only, `%XX` only, both. Stream cuts avoid escapes of every view. | `literal_escape_sequences_inside_keys` (a key containing `%61` in JSON with `\/`; a key containing `\u0061` in a URL and in JSON; streams agree). | Resolved |
| P25-C3 | Quiescence detail unredacted | The route uses the shared redactor; `check_quiescence` stores and returns the same redacted detail. | `advisory_detail_is_redacted_stored_and_returned`. | Resolved |
| P25-C4 | Verification observations persisted raw values | A verification version or path that needed redaction makes the item `verify_unavailable`, is never compared and is not published (the check runner's existing rule). | `tainted_verification_is_not_evidence`. | Resolved |
| P25-C5 | Missing store directory read as a missing key | Opening a missing `secrets/` is `Unavailable`; a journalled delete stays `deleting`. | `missing_directory_is_not_missing_key`. | Resolved |

On the review's performance note: a decoded view is skipped when the text
has none of its escape characters, and source spans are stored as a start
offset and a one-byte length. A release-build smoke run on 8 MiB took
about 7 ms (plain text) and 51 ms (escapes throughout) for whole-text
redaction, with an 86 MB peak for the test process.

**Mutation checks.** Seven mutations detected (holdback from the raw key
only, holdback from the smallest form, mixed view only, quiescence
returning raw detail, tainted verification accepted, missing directory as
not found). Checking escape boundaries in the mixed view only survives:
its boundaries include the other views' in the cases built, so checking
all three is kept as defence in depth.

**Verification.** `cargo test --workspace`: 514 passed, 2 ignored; clippy with
`-D warnings` and `cargo fmt --check` clean.
