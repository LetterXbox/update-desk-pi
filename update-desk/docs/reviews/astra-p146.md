# GPT-6 Astra review P146: Task 27 Part B, the P145 fixes

- **Review:** GPT-6 Astra, round P146 (2026-11-02), in its own worktree,
  of `git diff 251bea5..144b2dd`: the fixes for review P145 of PLAN M8
  Task 27 Part B (the `ud-root` wrapper core and the desk's request
  signer and client). Parts C to E were out of scope. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P146-C1 to C3)
  and a non-blocking note (C4). No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `144b2dd`.

---

## Part 1 — Review text (P146)

> **CHANGES REQUIRED**
>
> 1. **P146-C1 — High — `update-desk/crates/ud-core/src/redact.rs:785`**\
>    A cut can change JSON decoding beyond the fixed prefix mask. Consider an even run of 2,000 backslashes followed by literal `\u004b` and the remainder of the test key `WKEY`. The complete text decodes to the saved key. Cutting away the first backslash changes the parity: the window’s decoder consumes the escape’s backslash with the preceding one, leaving `u004b` and the key’s remaining characters unmatched. Those characters lie beyond the prefix mask; trailing filler also puts them outside the running-state tail mask.
>
>    **Suggested fix:** preserve decoder context across cuts, or conservatively scan all possible boundary contexts until they synchronize. Add cases covering long backslash runs, JSON/percent mixtures, base64 forms, and every cut position. The existing raw-key and multibyte tests do not cover this failure.
>
> 2. **P146-C2 — High — `update-desk/crates/ud-root/src/lib.rs:373`; `update-desk/crates/ud-root/src/systemd.rs:91`; `update-desk/crates/ud-adapters/src/root.rs:350`**\
>    The redaction guarantee depends on immutable earlier bytes, but output is neither append-only nor tracked across polls. Shrinking, replacing, or overwriting the file can leave a key fragment that no longer matches a saved key. A same-length rewrite can leave that fragment in the window’s unmasked interior.
>
>    This also occurs through normal wrapper behavior: `StandardOutput=file:` opens at byte zero without truncation, including for `ExecStopPost`. `record-result` writes its JSON answer there, potentially overwriting a key’s beginning while leaving its suffix. The stub redirects this answer to `/stub/post.log`, so it misses that behavior. Separately, cancelling after only a key prefix was written releases that prefix when the client removes the terminal tail mask.
>
>    **Suggested fix:** prevent `ExecStopPost` from overwriting action output and use a capture/redaction design that handles mutations explicitly. Fail closed on discontinuities, including same-size rewrites; terminal completion must not automatically expose unresolved secret prefixes. Add rewrite, replacement, shrink, cancellation-mid-key, and stop-post output cases.
>
> 3. **P146-C3 — High — `update-desk/crates/ud-adapters/src/root.rs:350`**\
>    Host-controlled metadata decides whether redaction protection applies. A hostile host can return a cut key suffix with `start: 0` and `size: text.len()`, disabling the prefix mask while satisfying validation. It can similarly claim `ended` to disable the tail mask—even without a result record. The offset check also accepts impossible combinations such as nonempty text with `start == size`.
>
>    **Suggested fix:** do not let untrusted offsets or terminal claims disable conservative boundary protection. Enforce reply-state/result consistency and feasible byte-length bounds, but recognize that syntactically valid offsets cannot establish trustworthy stream continuity. Add fake-transport cases with forged offsets and terminal states.
>
> Non-blocking note:
>
> - **P146-C4 — Low — `update-desk/crates/ud-root/Cargo.toml:22`; `update-desk/crates/ud-root/src/hooks.rs:1`:** these comments still claim release builds contain no hooks unconditionally. Apply the narrower documented-build wording already used in DESIGN and PLAN.
>
> The C2 cancellation fix and failed-stop stub are sound on inspection. The checked absolute executable ends `env`’s assignment parsing; subsequent arguments containing `=` or beginning with `-` remain command arguments. The state checks cover the actual writers’ phase/flag combinations, and I found no newly rejected record those writers produce. The metadata redaction, descriptor checks, and explicit namespace-skip changes address their corresponding findings.
>
> No private operational material was found in the reviewed additions. Parts C–E and owner decisions were excluded.
>
> This review was **read-only**: no files edited, created, or committed; no compilation, tests, network requests, or prohibited-directory reads.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted. C1 to C3 share one cause: the desk redacted a window whose position, contents and completion were all decided by the host. They are answered together by replacing the output design, not by patching each case.

| Finding | Response | Where |
|---|---|---|
| P146-C1 Decoding across a cut | The desk now keeps every byte it has received from offset 0, up to 1 MiB, and runs the whole stream through the existing stream redactor (DESIGN 9.4), which is never finished. No cut start exists, so no decoder context can be lost. `Redactor::redact_window` is removed, and ud-core is back to its state before P145. Tests cover a key in each form the redactor knows, with an answer ending at every offset inside it, in steps of 1, 3 and 7 bytes and across the 64 KiB chunk edge. The forms are: raw, after an even backslash run, after an even run before an escaped first character, JSON `\u`, percent, base64, base64 of `user:key`, and URL-safe base64. | `ud-adapters/src/root_output.rs`, `ud-adapters/tests/root_output.rs` |
| P146-C2 Output that can be rewritten | The unit uses `StandardOutput=append:` and `StandardError=append:`, so no command of the unit, including `ExecStopPost`, overwrites earlier bytes. `record-result` writes nothing at all to stdout or stderr: its exit status alone tells systemd the outcome. The desk always asks from what it holds minus a 1 KiB overlap and requires the overlap to match. A shrink, a replacement, a rewrite inside the overlap, an emptied or vanished file, or unrequested output makes the output discontinuous for good: nothing new is shown and no more is asked for. The tail that could still begin a saved secret is never shown, so a cancel in the middle of a key stays masked. The stub now appends `ExecStopPost`'s output to the unit's file as systemd would, and root-ns test `record_result_writes_nothing_into_the_output_file` proves the file holds only the action's own output. | `ud-root/src/systemd.rs`, `ud-root/src/lib.rs`, `ud-root/src/bin/stub.rs`, `ud-adapters/src/root_output.rs`, tests |
| P146-C3 Host metadata lifting masks | The desk chooses the offset: `status` and `cancel` carry a signed `output_from`. An answer is accepted only if it echoes that offset, has exactly the length the wrapper would send, has a `total` no smaller than what the desk holds, and matches the overlap. No host-claimed offset or state lifts a mask. The held-back tail is never flushed. Raw output never leaves the client: `Reply::output` is always `None`. Fake-transport tests forge the offset, total, length, hex and terminal state, and check that nothing shown changes. Output sent for an `act` is refused. | `ud-root-proto/src/{message,reply}.rs`, `ud-adapters/src/root.rs`, tests |
| P146-C4 Hooks wording | The comments in `ud-root/Cargo.toml` and `hooks.rs` now use the documented-build wording. | `ud-root/Cargo.toml`, `ud-root/src/hooks.rs` |

### Notes

DESIGN 14.4 and 9.4 now state the guarantee: the desk shows no byte of a saved secret, in any encoding the redactor knows, in the output from byte 0. Prefixes not yet resolved stay masked, and nothing further is shown after a discontinuity. The threat-model note says the only desk secret a host can hold is its own root-only request key; transformations outside the listed encodings remain 9.4's honest limit.

New or replaced designer's calls:
- systemd 240 is the floor, since `append:` needs it.
- An answer carries at most 64 KiB, with a 1 KiB overlap and a 1 MiB cap per request.
- The holdback is positional. The last `L − 1` characters are withheld for good and counted, because the redactor cannot report the longest suffix that begins a known encoding.
- Storing the output checkpoint with the request is left to Task 28, which owns the request record. Until then a desk restart loses the output shown so far, but never its continuity check.
- P145's margin rule and its "still being written" rule are removed.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, and also without `--all-targets` for `ud-root` and `ud-root-proto`;
- `cargo test --locked --workspace --no-fail-fast`: 1449 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 26 root-ns tests ran through `bwrap` and passed, none skipped;
- the release artifact is still `static-pie` and contains no hook marker or hook strings.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
