# GPT-6 Astra review P145: Task 27 Part B, the root wrapper core and signer

- **Review:** GPT-6 Astra, round P145 (2026-11-01), in its own worktree,
  of `git diff 572502f..251bea5`: PLAN M8 Task 27 Part B, namely the
  `ud-root` root wrapper core (signed messages, request files and states,
  transient units, `record-result`) and the desk's request keys, signer
  and client (DESIGN 14.4 §2). Parts C to E were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with five findings (P145-C1 to C5)
  and three non-blocking notes (C6 to C8). No private operational material
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `251bea5`.

---

## Part 1 — Review text (P145)

> **CHANGES REQUIRED**
>
> 1. **P145-C1 — High — `update-desk/crates/ud-adapters/src/root.rs:304`; `update-desk/crates/ud-root/src/lib.rs:365`**\
>    Redaction happens after output is truncated and treats each status response as complete text. A 64-character saved key beginning one byte before the retained tail exposes its remaining 63 characters. Polling while a key is only partly written similarly exposes its prefix.\
>    **Fix:** preserve streaming redaction context and holdback per request, and conservatively mask boundaries where output was discarded. Test both tail-boundary cuts and incremental writes of saved keys.
>
> 2. **P145-C2 — High — `update-desk/crates/ud-root/src/lib.rs:341`**\
>    After `systemctl stop`, `cancel` reports `ended` or `stopped_after_start` whenever a result exists, without checking whether the unit is gone. `stop` discards failures and timeouts, so its return provides no completion guarantee. This contradicts Part B’s explicit terminal-state rule.\
>    **Fix:** route this path through `derive`, retaining `running` until the unit satisfies `gone()`. Add a stub case where stopping fails or times out after a result appears while the unit remains loaded.
>
> 3. **P145-C3 — Medium — `update-desk/crates/ud-root/src/systemd.rs:69`**\
>    `env_clear()` sanitizes `systemd-run`, but the action is spawned separately by the system manager. The transient unit specifies neither the promised environment nor an environment-clearing launcher. Its action can therefore receive manager defaults, a different PATH, and a non-C locale. The current environment test observes only the submitting process.\
>    **Fix:** enforce the fixed environment inside the transient unit before executing the verb. Verify the action’s environment, including with conflicting manager defaults. Sudo’s `env_reset` cannot solve this separate inheritance path.
>
> 4. **P145-C4 — Medium — `update-desk/crates/ud-root/src/state.rs:68`**\
>    The consistency check accepts impossible `cancelled_before_start` records—for example, `claimed_by:"status"`, or `claimed_by:"act"` with a verb and no flags. Those records become authoritative “not run” answers instead of `interrupted`. The actual cancellation writer always uses `claimed_by: Cancel` and no verb.\
>    **Fix:** validate the complete reachable-state invariants, including claimant and verb requirements. Extend corruption tests with syntactically valid but impossible records.
>
> 5. **P145-C5 — Medium — `update-desk/crates/ud-adapters/src/root.rs:299`**\
>    Only `output.text` is redacted. Host-supplied `refused.detail` and result strings pass through unchanged, and deserialization imposes no result-string grammar. A reply containing a saved secret in these fields escapes the client’s redaction boundary.\
>    **Fix:** validate result metadata and redact or discard all host-supplied free text before returning it. Add fake-transport tests placing saved secrets in each returned string field.
>
> Non-blocking notes:
>
> - **P145-C6 — Low — `update-desk/crates/ud-root/Cargo.toml:35`:** ordinary release workspace builds do not enable hooks through the listed dependencies. However, release builds including test targets, or explicit feature selection, can contain hooks. Narrow the unconditional “release build has none” claim and ensure release-artifact verification checks feature exclusion. Client rejection occurs after wrapper execution.
> - **P145-C7 — Low — `update-desk/crates/ud-root/src/checks.rs:75`:** checks and opens are separate, so concurrent privileged replacement can invalidate the symlink/ownership check. Root-owned, non-writable ancestors prevent an ordinary account from exploiting that race. Descriptor-relative, no-follow opens would strengthen the guarantee.
> - **P145-C8 — Low — `update-desk/crates/ud-root/tests/root_ns.rs:75`:** successful-test output capture normally hides the skip notice, making unavailable namespaces appear as passing tests. Ensure the runner exposes skips. The ten-second assertion at line 901 is also sensitive to machine load.
>
> The namespace tests retain production authentication and ownership checks; their synthetic cgroup file and systemd stubs do not establish real kernel/systemd behavior. I found no private operational material in the additions. Parts C–E were excluded as requested.
>
> This review was read-only: no files edited, created, or committed; no compilation, tests, network requests, or prohibited-directory reads.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted.

| Finding | Response | Where |
|---|---|---|
| P145-C1 Redaction after truncation | The wrapper now reports which byte range of the output file it returns (`start`, `size`). The desk redacts with a new `Redactor::redact_window`. Besides redacting saved keys, it masks the first `L − 1` + 4 characters after a cut start, where L is the longest encoded form of any saved key (the DESIGN 9.4 stream holdback) and the 4 cover a split character. It masks as many at the tail until the unit has ended with its result. Each answer is safe on its own and the file only grows, so polling reveals nothing more than a single answer does. Tests: cuts at every offset inside a key, a cut through a multibyte character, every prefix of a key being written, and the same through the client. | `ud-core/src/redact.rs`, `ud-root/src/lib.rs`, `ud-adapters/src/root.rs`, tests |
| P145-C2 Cancel after a failed stop | After `systemctl stop`, `cancel` goes through `derive`, so it reads *running* until the unit is gone. New root-ns test `cancel_with_a_failed_stop_reads_running_until_the_unit_is_gone`: the stub records a result, keeps the unit loaded and fails `stop`. The test sees *running*, then *stopped after start* once the unit is unloaded. | `ud-root/src/lib.rs`, `ud-root/src/bin/stub.rs`, tests |
| P145-C3 Action environment | The unit runs `/usr/bin/env -i PATH=… LC_ALL=C <argv>`, and `env` joins the ownership-checked fixed executables. New root-ns test `action_runs_with_the_fixed_environment_despite_the_manager`: the stub starts the command under a conflicting manager environment (another PATH, a German locale, `NOTIFY_SOCKET`). The action sees exactly the fixed environment. | `ud-root/src/systemd.rs`, `ud-root/src/checks.rs`, tests |
| P145-C4 Impossible state records | A stored state is accepted only in the exact form the wrapper writes, with claimant, verb, flags, result and grammars all checked. *Cancelled before start* requires claimant `cancel`, no verb, no flags and no result. The corruption test gains 13 well-formed but impossible records, each reading as *interrupted*. A control case confirms that the record `cancel` really writes still reads as *cancelled before start*. | `ud-root/src/state.rs`, tests |
| P145-C5 Host-supplied strings | The client checks the version, hash, result fields and output offsets against strict grammars from `ud-root-proto`; `record-result` writes under the same grammars. Any breach refuses the whole answer as `BadAnswer`. A refusal's detail is kept only when it is a plain absolute path. Every remaining string is redacted, since a saved key can also fit a grammar. A fake-transport test places a saved key in each returned field. | `ud-root-proto/src/{grammar,reply}.rs`, `ud-adapters/src/root.rs`, tests |
| P145-C6 Hooks claim | DESIGN and PLAN limit "no hooks" to the release artifact built as documented (`cargo rustc --release -p ud-root --bin ud-root -- -C target-feature=+crt-static`). A hooked build carries the marker `UD-ROOT-TEST-HOOKS-BUILT`, which Part E's bundle step must refuse. Test `test_build_carries_the_hooks_marker`. On the build host the release artifact is `static-pie` and contains neither the marker nor the hook strings; the test build contains each. | `ud-root/src/lib.rs`, DESIGN 14.4, PLAN Task 27 |
| P145-C7 Check then open | File reads use `O_NOFOLLOW` and `O_NONBLOCK`, through the `libc` crate (already in the lock). The key and host-id files are checked again for owner and mode on the opened descriptor. Executables are still checked by path and run by path. DESIGN states this as an honest limit, since only root could swap one in between. | `ud-root/src/checks.rs`, `ud-root/Cargo.toml`, DESIGN 14.4 |
| P145-C8 Hidden skips, timing | When no namespace is available, the root-ns tests fail unless `UD_SKIP_ROOT_NS=1` is set. The test file and the PLAN test-kinds row document the variable. The 10-second assertion is gone and the stub's lock wait is 60 s. | `ud-root/tests/root_ns.rs`, PLAN |

### Notes

New designer's calls, listed in DESIGN 14.4 "As built (Part B)":
- the action's environment comes from the ownership-checked `/usr/bin/env -i`;
- the masking margin at a cut end is `L − 1` + 4 characters;
- output counts as still being written in every state except *ended* and *stopped after start*;
- `/usr/bin/env` is one of the fixed executables.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, and also without `--all-targets` for `ud-root` and `ud-root-proto` (the hook-free build);
- `cargo test --locked --workspace --no-fail-fast`: 1444 passed, 0 failed, 13 ignored (the existing environment-gated tests).

All 25 root-ns tests ran through `bwrap` and passed, none skipped. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
