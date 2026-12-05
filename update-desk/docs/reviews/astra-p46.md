# GPT-6 Astra review P46: findings and responses

- **Review:** GPT-6 Astra, round P46 (2026-10-28), of PLAN Task 16 (tool
  socket and Pi extension), range `bfb7045..7434b98`, in its own worktree.
- **Verdict:** changes required: 4 Important (C1–C4, C4 also as a design
  objection), 1 Minor (C5).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (P46)

> P46: changes required — Critical: 0 / Important: 4 / Minor: 1.
>
> 1. **P46-C1 — Important — `update-desk/crates/ud-assistant/src/tools.rs:569`**  
>    Release-note bodies are cut at 8 KiB **before** redaction. A saved secret crossing that boundary becomes an incomplete secret that the final redactor cannot recognize.  
>    **Evidence:** the boundary probe returned all but the last two bytes of a synthetic saved key. The existing response-cap test passes because its secrets precede the cut.  
>    **Fix:** redact each complete note before applying its body cap, then retain the final value-level redaction and response cap.
>
> 2. **P46-C2 — Important — `update-desk/crates/ud-assistant/src/tools.rs:748`, `:783`**  
>    Suggestion and proposal validation checks `a.to_string()` instead of decoded string values. Serialization adds an escape layer that hides supported secret encodings from the matcher.  
>    **Evidence:** a value containing the synthetic key encoded as literal `\uXXXX` sequences is recognized by `contains_secret(value)`, but both tools return HTTP 200 and persist it in suggestion notes or a draft note.  
>    **Fix:** recursively check decoded string values and input keys before storage. Add encoded-secret regression tests for both tools.
>
> 3. **P46-C3 — Important — `update-desk/crates/ud-assistant/src/tools.rs:661`, `:687`**  
>    The shared check flag is released only after `run_check().await` returns normally. Cancelling the request leaves it permanently set. Subsequent checks using that flag are blocked.  
>    **Evidence:** reproduced both by aborting the handler and by disconnecting a real Unix-socket client during a delayed probe. A normally completed re-check releases the flag successfully.  
>    **Fix:** give check execution cancellation-safe ownership and cleanup. Release the gate after probe work has stopped, including disconnect, shutdown and error paths; reconcile interrupted-check bookkeeping.
>
> 4. **P46-C4 — Important — `update-desk/crates/ud-assistant/src/tools.rs:930`, `:956`**  
>    Shutdown aborts the serving task, but accepted connection work survives. `retire()` prevents later authorization checks; it does not cancel already-authorized operations.  
>    **Evidence:** discovery paused inside a fake transport, then `shutdown()` ran. Discovery subsequently stored a suggestion and returned HTTP 200 over the existing socket.  
>    **Fix:** track and cancel/drain connection and tool tasks, await their termination, and prevent post-retirement mutations. Coordinate this with C3’s gate cleanup.
>
> 5. **P46-C5 — Minor — `update-desk/crates/ud-assistant/src/tools.rs:655`**  
>    Budget is consumed before checking whether another check holds the gate. A busy refusal therefore prevents retrying that record for five minutes and consumes the hourly allowance without running a probe.  
>    **Evidence:** first request returned 409 while busy; after releasing the gate, the retry returned 429.  
>    **Fix:** acquire the gate before charging the execution budget, with cancellation-safe release when budget admission fails.
>
> **Design objections:** I object to treating accept-loop abort and socket unlinking as complete launch shutdown; accepted work needs explicit cancellation/drain semantics. Otherwise, the stated choices—redacted owner-trusted argv, inert drafts, delegation-gated reports, and an initially empty release-note cache—are reasonable.
>
> The authority separation is satisfactory in the reviewed paths: the router contains the ten intended tools and handshake, with no owner approval/configuration routes. Suggestions use backend validation; proposed commands remain inert; proposals insert drafts without creating plans or batches. Reports cannot set verification state. Token formatting avoids Debug disclosure, permissions and launch-name validation are present, and duplicate binding preserves the existing socket.
>
> The tests cover useful positive and refusal paths, but miss the failures above. In particular:
>
> - `token_invalid_after_child_exit` closes its connection before shutdown and does not exercise child exit or in-flight work.
> - `recheck_rate_limited` never saves scope, so its first request does not execute a probe; it merely asserts that the result is not 429.
> - The Node tests verify registration, forwarding and guard behavior using mocks; they do not validate real-Pi startup.
>
> Verification:
>
> | Command/check | Result |
> |---|---|
> | Build host: `timeout -k 10 900 cargo test --offline --locked -j 8 --workspace --no-fail-fast` | **705 passed, 5 ignored** |
> | Local: `node --test test/*.test.ts` | **6 passed** |
> | Build host: `timeout -k 10 180 cargo test --offline --locked -j 8 -p ud-assistant --test p46_probes --no-fail-fast` | **2 passed, 7 failed**, reproducing the five findings |
> | `cargo fmt --check`; `git diff --check` | Passed |
>
> Reviewer probes also verified the request-size limit, preservation of a pre-existing socket, and successful re-check execution with saved scope.
>
> I did not rerun real Pi or verify optimized machine-code constant-time behavior. Task 17 still needs actual child-reaper integration, validated startup handshakes, and wiring to the owner’s gate and process-wide budget; the current owner gate is a separate, non-`Arc` field. Tasks 20/21 retain cache population, owner review of drafts, and delegation integration.
>
> Final integrity: branch `t3/review-task16-pi-tools`; HEAD `7434b98da49830115aefca27c3958a2635471a4b`; working tree clean. No tracked-file changes, commits or pushes. The review directory on the build host was removed. Reviewer probes and sanitized evidence logs remain in permitted local scratch.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P46-C1 | Note bodies cut before redaction | Each body is redacted whole, then cut at 8 KiB; the final value-level redaction and the response cap stay. | `release_note_key_across_cut` (a key starting 10 bytes before the cut: no prefix of 8 or more characters returned). | Resolved |
| P46-C2 | Secret check on serialized text | `holds_secret` walks the input and checks each decoded string value and key, which is what would be stored. Suggestions and proposals use it. | `encoded_key_refused_before_storage` (the key written with a literal `\u0073`: both tools refuse it, and nothing is stored). | Resolved |
| P46-C3 | Cancelling a re-check leaves the flag set | The re-check runs in its own spawned task that owns a `GateGuard`. A caller that goes away no longer cancels the check: it runs to its end, records its finish like any check, and the guard releases the flag however the task ends. | `recheck_outlives_its_caller_and_releases_flag` (caller aborted mid-probe; the flag is released and the check recorded as finished). | Resolved |
| P46-C4 | Shutdown leaves accepted work running | Agreed with the design objection. `alive` is now an `RwLock`. Every store write runs under its read lock and checks it, and so does starting a re-check; `retire` takes the write lock. Once `retire` returns, no tool writes and no re-check starts, and a request accepted earlier gets *This session has ended* (410) instead of writing. (Corrected after P47-C3: as first written here this said nothing more is written; a re-check already started still writes its results while shutdown drains it.) `ToolServer::shutdown` is now async: it retires, stops accepting, removes the socket and drains the re-checks the launch started. Each is bounded by its probes' timeouts, so none is cut short with its bookkeeping open. | `retired_session_writes_nothing` (discovery paused in the transport, then retired: 410, nothing stored); `drain_waits_for_running_recheck`. | Resolved |
| P46-C5 | A busy refusal charges the budget | The flag is taken first, under its guard; the budget is charged only once the check will run. | `busy_refusal_charges_no_budget`. | Resolved |

Also from your notes: `recheck_rate_limited` now saves the scope and
asserts that its first re-check runs a probe. Wiring the owner's check flag
and the process budget into the server, and calling `shutdown` where the
child is reaped, are Task 17's (the owner's flag is a plain field in
`ud-web` today).

**Your probes, against these fixes:** 8 of 9 pass. The one that fails,
`p46_cancelled_recheck_releases_owner_gate`, expects the flag to be free at
the moment the caller is aborted. With this fix the re-check keeps running
until its probe finishes and then releases the flag, which is your
suggested fix ("release the gate after probe work has stopped"). The
real-socket `p46_socket_disconnect_releases_owner_gate`, which waits for
that, passes.

**Mutation checks.** All six detected:
- Cutting the note before redaction: `release_note_key_across_cut`.
- Checking the serialized text: `encoded_key_refused_before_storage`.
- The guard not releasing the flag: `recheck_outlives_its_caller_and_releases_flag`, `drain_waits_for_running_recheck`, `recheck_rate_limited`.
- Writing after retirement: `retired_session_writes_nothing`.
- `drain` not waiting: `drain_waits_for_running_recheck`.
- Charging the budget before taking the flag: `busy_refusal_charges_no_budget`.

**Verification.** On the build host: `cargo test --workspace`: 711 passed,
5 ignored (the tool tests twice, 33 passed each time); clippy with
`-D warnings` clean; `cargo fmt --check` and `git diff --check` clean. The
Node tests are unchanged and still pass (6).
