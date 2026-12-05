# GPT-6 Astra review P24: findings and responses

- **Review:** GPT-6 Astra, round P24 (2026-10-26), of PLAN Task 13
  (secret store and redactor), range `a73ffa2..86f6f6f`, in its own
  worktree.
- **Verdict:** changes required: 9 Important (C1–C9) and 4 Minor
  (C10–C13).
- **Responses:** Opus 5.5, in the commit that adds this file. Owner
  decision 17 (no OS keyring in v1) was recorded meanwhile.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P24)

> **P24: changes required — Critical: 0 / Important: 9 / Minor: 4.**
>
> Reviewed `a73ffa2..86f6f6f`. Findings below use repository-relative paths. All reproductions used synthetic keys.
>
> **P24-C1 — Important — Streaming JSON bypasses whole-text redaction.**  
> `update-desk/crates/ud-core/src/redact.rs:373`
>
> `split_stream` matches literal forms but does not perform the JSON-aware pass. With a partially escaped key in a JSON value followed by 1,000 padding characters, `push` releases the complete encoded key; `finish` cannot recover the flushed JSON context. Whole-text `redact` removes the same key.
>
> **Evidence:** `mixed_json_stream_must_agree_with_whole` failed, with the complete escaped key surviving.  
> **Fix:** recognize escaped secret forms incrementally before flushing, or retain sufficient JSON parsing state. Test long documents and every chunk boundary, including a single large `push`.
>
> **P24-C2 — Important — Valid mixed encodings evade matching and outbound detection.**  
> `update-desk/crates/ud-core/src/redact.rs:92`
>
> The enumerated forms cover uniform encodings, not arbitrary equivalent representations. For synthetic key `ab9/x+Yz_Q7~kL2mN4pR`, all these evade `contains_secret`:
>
> - `%61b9/x+Yz_Q7~kL2mN4pR`
> - Fully percent-encoded text mixing uppercase and lowercase hex.
> - A log fragment containing `\u0061b9\/x+Yz_Q7~kL2mN4pR`.
>
> **Evidence:** three independent regression assertions failed.  
> **Fix:** use bounded escape-aware matching with source-span tracking for mixed percent and JSON escapes, including text outside complete JSON documents. Apply the same logic to outbound detection and streaming.
>
> **P24-C3 — Important — JSON object names are never decoded and checked.**  
> `update-desk/crates/ud-core/src/redact.rs:354`
>
> The JSON traversal visits object values only. A partially escaped saved key used as an object name survives redaction and returns `false` from `contains_secret`.
>
> **Evidence:** `{"\u0061b9\/x+Yz_Q7~kL2mN4pR":"bad key"}` bypassed detection.  
> **Fix:** inspect object names as well as values. Define safe handling of name collisions after redaction.
>
> **P24-C4 — Important — Executor error details bypass the supplied redactor.**  
> `update-desk/crates/ud-exec/src/lib.rs:680`
>
> Successful stdout/stderr evidence is scrubbed, but transport-error strings flow directly into persisted item details and events. Existing tracing exits also remain unsanitized, including `ud-web/src/errors.rs:27`.
>
> **Evidence:** a fixture transport returned `Connect("synthetic-transport-secret123")` while that key was registered in the supplied redactor. SQLite retained:
>
> `outcome unknown (could not connect: synthetic-transport-secret123); observed version 1.1.0 ...`
>
> **Fix:** scrub free-text errors before every persistence, logging, and presentation boundary. Task 13’s wiring does not yet satisfy DESIGN 9.4’s “every exit” requirement.
>
> **P24-C5 — Important — Directory validation is vulnerable to pathname replacement.**  
> `update-desk/crates/ud-secrets/src/file.rs:75`
>
> `check_dir` validates a pathname; subsequent operations resolve it again. `O_NOFOLLOW` protects the final file component, not the directory component.
>
> **Evidence:** a deterministic local interposer replaced the checked directory with a symlink immediately after metadata retrieval. `put` returned `Ok(())` and wrote the key into the redirected, mode-0777 directory. The resulting file remained 0600; this reproduces directory-validation bypass, not world-readable file contents.
>
> **Fix:** anchor operations to a validated directory descriptor and use descriptor-relative creation, linking, removal, and syncing. Define and test directory-replacement behavior.
>
> **P24-C6 — Important — Temporary plaintext survives successful deletion or reconciliation.**  
> `update-desk/crates/ud-secrets/src/file.rs:95`
>
> Temporary-file removal errors are discarded. Crashes before publication also leave temporary files that journal reconciliation never examines.
>
> **Evidence:**
>
> - Forced temporary-file unlink failure: `put` and subsequent `delete` both returned `Ok(())`, while the temporary file still contained the key.
> - Process exit after temporary-file `fsync`: reconciliation marked the operation `Abandoned`, but its plaintext temporary file remained.
>
> **Fix:** make temporary-file cleanup recoverable and journal-associated. Do not report complete removal while a temporary copy remains; add crash and cleanup-failure tests.
>
> **P24-C7 — Important — Journal operations cannot identify different old and new backends.**  
> `update-desk/crates/ud-secrets/src/ops.rs:48`
>
> Operations record slots without backends, and `replace`/`reconcile` receive one store. A backend switch therefore attempts old-slot deletion against the new store. Its `NotFound` becomes successful removal.
>
> **Evidence:** replacing a memory-backed credential with a private-file credential returned `old_removed=Ok(())` and finished the journal operation while the old memory-store key remained.
>
> **Fix:** record the backend for each referenced slot and resolve cleanup against that recorded backend. Preserve this information through startup recovery and status reporting.
>
> **P24-C8 — Important — Replace trusts the commit hook and ignores a failed state comparison.**  
> `update-desk/crates/ud-secrets/src/ops.rs:172`
>
> If the hook returns success without marking the operation committed, `replace` deletes the old key, ignores `set_state(...Committed, Done)` returning `false`, and reports success. Reconciliation then deletes the new key as an uncommitted write.
>
> **Evidence:** a deliberately nonconforming hook reproduced that entire sequence, leaving neither key. This is an unenforced caller contract, not a failure of an existing Task-14 caller.
>
> **Fix:** verify the committed-state postcondition before deleting the old slot, and treat unexpected `false` state transitions as errors. The eventual hook must still perform the revision/state update atomically.
>
> **P24-C9 — Important — Wall-clock adjustment defeats the ten-minute minimum.**  
> `update-desk/crates/ud-core/src/redact.rs:281`
>
> Retirement timestamps and pruning use UTC wall time despite the clock interface exposing monotonic time.
>
> **Evidence:** advancing only `TestClock`’s wall clock by eleven minutes removed a retired matcher with **zero monotonic elapsed time**.
>
> **Fix:** measure retirement retention with the injected monotonic clock. Test forward and backward wall-clock adjustments.
>
> **P24-C10 — Minor — The call-site tripwire accepts new unaudited accessors.**  
> `update-desk/crates/ud-secrets/tests/expose_secret_callsites.rs:55`
>
> Two compiling mutations passed:
>
> - A new accessor placing `use secrecy::ExposeSecret as _; self.secret.expose_secret()` on one line—the whole line is skipped.
> - A new `pub async fn` accessor following `plain_for_store`—the scanner attributes its call to the preceding audited function.
>
> **Fix:** use syntax-aware scope/call analysis, with explicit macro treatment and regression fixtures for these bypasses. A standalone aliased import does not itself defeat method-name scanning; the demonstrated inline statement does.
>
> **P24-C11 — Minor — JSON pattern matches are misclassified as saved secrets.**  
> `update-desk/crates/ud-core/src/redact.rs:317`
>
> `contains_secret` calls `redact_json`, which applies generic key-shaped patterns. Consequently, `{"message":"Bearer unrelated12345"}` is classified as containing a saved key even when it does not.
>
> **Fix:** separate saved-secret detection from generic-pattern redaction. DESIGN 9.4 distinguishes refusal from a confirmable warning.
>
> **P24-C12 — Minor — `finish` bypasses stream-buffer zeroization.**  
> `update-desk/crates/ud-core/src/redact.rs:423`
>
> `finish` moves the plaintext buffer into an ordinary `String`; `Drop` subsequently zeroizes an empty buffer. The moved allocation is freed without zeroization. Matcher construction also creates ordinary plaintext-bearing temporaries before wrapping retained forms.
>
> **Evidence:** direct ownership/data-flow inspection; no heap-forensics claim.  
> **Fix:** retain zeroizing ownership through completion and audit intermediate form-building allocations.
>
> **P24-C13 — Minor — Keyring no-overwrite behavior is not atomic.**  
> `update-desk/crates/ud-secrets/src/keyring.rs:78`
>
> The `get`-then-`set` sequence allows two concurrent puts to observe absence and both succeed for the same slot.
>
> **Evidence:** a barrier-controlled fake backend reproduced two successful puts. No OS keyring is linked in this build.
>
> **Fix:** require atomic insert-if-absent semantics or explicitly constrain and enforce the concurrency model before enabling a real backend.
>
> **Satisfactory**
>
> - The 146 committed core/secrets tests passed, including compile-fail doctests.
> - `ApiKey` lacks direct printing, serialization, cloning, and plaintext accessors. Store errors do not format key contents.
> - Child injection intentionally exposes the key through the supplied `Command`: `Debug` and `get_envs` can read it back. Downstream command logging therefore needs explicit auditing.
> - Additional tests passed for standard/URL-safe base64, padded/unpadded forms, username lengths 0–17, non-ASCII keys, UTF-16 surrogate pairs, character-boundary splits, and holdback shrink preserving current-key redaction.
> - Guard acquisition and pruning are mutex-serialized; held `KeyUse` guards preserve retired matchers.
> - Normal file permissions, slot no-overwrite, error distinctions, and documented sequential journal recovery behaved as tested.
> - Six safeguard-removal mutations were caught. The two tripwire mutations survived.
> - `late_child` checks late output consumption, but its fixed sleep does not deterministically prove emission happened after replacement. A parent/child handshake would establish that ordering.
> - The absent OS backend and deferred SQLite journal are explicitly disclosed in the “As built” text.
>
> **Verification**
>
> Used scratch-local copies and output, `PATH=$HOME/.cargo/bin:$PATH`, and Cargo `--offline --locked -j 4`.
>
> - `cargo test -p ud-core -p ud-secrets`: **146 passed**.
> - Reviewer core tests: **2 passed, 7 failed**, exposing the redaction and retirement issues above.
> - Reviewer secret-store and executor fixtures reproduced the journal, keyring, cleanup, and persisted-error findings.
> - `cargo check --workspace`, `cargo fmt --all --check`, and `git diff --check`: passed.
> - Source-removal mutations were restored; copied original Rust sources matched the checkout.
>
> I did not verify a real OS keyring, non-Linux behavior, actual power-loss durability, or the future Task-14 transactional implementation. No network, real-host SSH, model inference, prohibited-directory reads, commits, or pushes were used.
>
> Final integrity: branch `t3/secret-store-redactor-review`, HEAD `86f6f6f3db94e94aa57deec992eb6f5b3e6e881e`, **clean**, with empty staged and unstaged diffs. Removed **1.51 GiB** of scratch build output.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P24-C1 | Streaming JSON bypassed whole-text redaction | The JSON-aware pass is gone; keys are matched in a decoded view of any text, which streams and whole texts share, so they agree. | `mixed_json_stream_agrees_with_whole` (every chunk boundary and one large push, 1,000 padding characters). | Resolved |
| P24-C2 | Mixed encodings evaded matching and detection | The decoded view decodes every `%XX`, `\\uXXXX` and JSON escape left to right, mapping decoded bytes to source spans; `contains_secret` and streams use the same spans. | `redacts_mixed_encodings_anywhere` (the review's three forms and an uppercase `\\u` with `%2B`). | Resolved |
| P24-C3 | JSON object names unchecked | Covered by the decoded view, which does not distinguish names from values. | `redacts_json_object_names`. | Resolved |
| P24-C4 | Executor error details bypassed redaction | Every free-text detail, reason, note and event the executor stores goes through the context's redactor (a store wrapper shadowing the writing methods); quiescence details too. The process log redacts every formatted event before stderr, with the redactor the web shares. | `transport_errors_are_redacted_before_storage`, `probe_output_is_redacted_before_storage`. | Resolved |
| P24-C5 | Directory validated by path | Each call opens the directory with `O_DIRECTORY | O_NOFOLLOW`, checks the descriptor, and works relative to it (`openat`, `linkat`, `unlinkat`, `fsync`). | `replaced_directory_is_refused` (a public and a private symlinked directory; nothing written). | Resolved |
| P24-C6 | Temporary plaintext survived | A temporary name that cannot be removed fails the write; `delete` removes the slot's temporary copies too, so `reconcile` of an interrupted write removes them. | `delete_removes_leftover_temporary_copies`. | Resolved |
| P24-C7 | Journal could not tell backends apart | Ops record each slot's backend; `replace` takes the old slot's store; `reconcile` resolves each recorded backend (absent → pending, `Unavailable`); statuses name that backend. | `replace_across_backends_cleans_the_old_store`, `reconcile_with_an_absent_backend_stays_pending`. | Resolved |
| P24-C8 | Replace trusted the commit hook | After the hook, the op is read back; unless `committed`, the old slot is left and an error returned. A failed `committed → done` transition is an error. | `uncommitted_hook_keeps_the_old_key`. | Resolved |
| P24-C9 | Wall-clock adjustment defeated the minimum | Retirement time is the clock's monotonic instant. | `retirement_uses_monotonic_time` (wall forward 30 minutes and back a day: still redacted; ten monotonic minutes: dropped). | Resolved |
| P24-C10 | Tripwire bypasses | Token scan: comments and literals skipped, every token counted wherever it sits, attributed by brace depth; each audited function must have exactly one call. | `tripwire_scanner_cases` (both bypasses, literals, comments); both bypasses applied to the real `lib.rs` fail `expose_secret_callsites_tripwire`. | Resolved |
| P24-C11 | Patterns counted as saved keys | `contains_secret` uses saved-key spans only. | `patterns_are_not_saved_keys`. | Resolved |
| P24-C12 | `finish` and matcher temporaries not zeroized | The stream buffer stays zeroizing through `finish` and grows by copying; matcher forms and base64 intermediates are built in zeroizing buffers. | Inspection (no forensic test). | Resolved |
| P24-C13 | Keyring no-overwrite not atomic | `KeyringApi::add` is an atomic insert-if-absent (`AlreadyExists` → `Corrupt`); the store has no get-then-set. | `keyring_put_is_insert_if_absent` (barrier, two writers, exactly one wins). | Resolved |

The review's note on `late_child` is answered: the child now prints only
after the parent's signal on stdin, after the replace. `inject_env` still
places the key in the `Command` by design; its future caller (Task 17) must
not log the command.

**Mutation checks.** 15 mutations detected, including both tripwire
bypasses applied to the real `lib.rs`. Three needed stronger tests first
(the escape cut, the executor's two write paths, a private symlinked
directory).

**Verification.** `cargo test --workspace`: 509 passed, 2 ignored; clippy
with `-D warnings` and `cargo fmt --check` clean.
