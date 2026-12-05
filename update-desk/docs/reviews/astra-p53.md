# GPT-6 Astra review P53: Task 18

- **Review:** GPT-6 Astra, round P53 (2026-10-28), of Task 18 (billable
  connection test), commit `04f6126`, in its own worktree.
- **Verdict:** changes requested: 2 Major (C1, C2), 1 Minor (C3).
  Positions 1–4 and 6–8 accepted; position 5 rejected as implemented (C2).
- **Responses:** Opus 5.5. C1 was fixed in `5a8b50a` while the review ran;
  the rest in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths.

---

## Part 1 — Review text (P53)

> **CHANGES REQUESTED**
>
> 1. **P53-C1 — Major — malformed test requests can disclose secrets.**\
>    [settings.rs:820](update-desk/crates/ud-web/src/routes/settings.rs:820) uses Axum’s `Json<TestBody>` instead of the existing `SecretJson` extractor. A request containing a key as an unknown field name, or as the string value of `expected_rev`, produces a rejection quoting that text. Axum’s plain-text rejection bypasses `redact_error_messages`, which only processes JSON responses. This violates DESIGN 6.8’s fixed-message extractor requirement.
>
>    **Fix:** use `SecretJson<TestBody>`. Add malformed-request tests covering secret-bearing field names and wrong-type values, asserting that responses and captured logs contain no secret.
>
> 2. **P53-C2 — Major — missing prompt acknowledgement can be reported as success.**\
>    [conntest.rs:301](update-desk/crates/ud-assistant/src/conntest.rs:301) immediately judges every non-aborted settlement. However, `Session::uncertain` releases buffered events—including `Settled { aborted: false }`—after the prompt-response timeout, before emitting `Stopped(prompt_response_timeout)`.
>
>    **Failure scenario:** use the existing fake’s `settle_without_response` flag with a successful `FAKE_PI_MESSAGE`. Pi emits text and settlement but never acknowledges the prompt. At the response timeout, the test consumes the released settlement and returns success, ignoring the subsequent uncertainty reason. Without an assistant message, it returns `provider_error` instead. Both contradict DESIGN 6.7–7.6 and position 5.
>
>    **Fix:** preserve authoritative acknowledgement/response-timeout information through the session interface and give uncertainty precedence over buffered settlement. Add connection-test regressions for settlement without a response, both with and without assistant text; retain successful handling of events preceding an eventual timely response.
>
> 3. **P53-C3 — Minor — URL reduction misses case variants.**\
>    [conntest.rs:463](update-desk/crates/ud-assistant/src/conntest.rs:463) searches only lowercase `http://` and `https://`. A provider message containing `HTTPS://api.example/private/path?request_id=internal-id` retains its path and query in the response and saved page result. Saved-key redaction still operates, but the promised scheme-and-host-only sanitization does not.
>
>    **Fix:** recognize HTTP(S) schemes case-insensitively, preserving redaction-before-reduction-before-truncation. Test uppercase and mixed-case schemes.
>
> The author positions are:
>
> 1. **ACCEPT.** Missing key, mismatched binding, and unvalidated provider are admission refusals before launch; 422 is appropriate.
> 2. **ACCEPT.** The shared application-state atomic guard covers startup through teardown and publication. Coordination with future assistant sessions is outside Task 18.
> 3. **ACCEPT.** Dropping the request’s join handle detaches the spawned test. Its guard remains owned by that task, and a current result is retained.
> 4. **ACCEPT.** For an acknowledged, normally settled run, missing assistant text is `provider_error`; `length` with text demonstrates a provider response.
> 5. **REJECT as implemented.** The proposed distinctions are sound, but P53-C2 violates the missing-acknowledgement rule.
> 6. **ACCEPT for the documented Pi forms.** Quota/context codes precede HTTP status classification. Mapping indistinguishable `Connection error.` failures to `network_unreachable`, without inventing TLS-specific certainty, is reasonable.
> 7. **ACCEPT.** One-time discovery, Pi canonicalization, the empty extension path, and startup cleanup match the Task 18/19 boundary. The store’s instance lock protects cleanup from another active instance using that state directory.
> 8. **ACCEPT.** Check settings uses startup discovery state, marks missing Pi as not OK, and does not execute Pi. The Task 18 paragraph explicitly documents deferred version checking.
>
> Verification: inspected `c77c010..04f6126`, the requested documentation, implementation, and tests, including session uncertainty handling, credential operations, redaction middleware, and instance locking. `git diff --check` and Node syntax checks for `app.js` and `loopback_provider.mjs` passed. Cargo and rustc were absent from PATH, so I did not run Rust tests or clippy. I did not run real Pi or independently reproduce the reported runtime/mutation results. No network requests or repository changes were made; the working tree remained clean.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P53-C1 | The test route's body could quote a key | Found before the review returned, and fixed in `5a8b50a`: the route parses through `SecretJson`, whose refusal is a fixed message and which logs nothing about the body (`body.rs`). DESIGN 6.8's response row was aligned in the same commit. | `no_route_quotes_refused_input` now sends the route a key as `expected_rev` and as a field name. It failed on `04f6126` (the 422 quoted the key) and passes since. | Resolved |
| P53-C2 | A run Pi reported without answering the prompt could be judged | The session gives up on the prompt's response by passing on what Pi reported meanwhile, settlement included, then stopping with `prompt_response_timeout`. Its state is already `Uncertain` when those events are sent. So on a settlement, if the session is `Uncertain` or `Stopped`, the test waits for the stop reason. If that reason is `prompt_response_timeout`, the result is `uncertain`, *not acknowledged in time*. Otherwise the run is judged as before. A `Stopped(prompt_response_timeout)` on its own gives the same message. The session's interface is unchanged. | `no_prompt_response_is_uncertain` adds `settle_without_response` with a successful message and without one: both are `uncertain`. With `settled_before_response`, where the events come before a response that does arrive, the result is still a success. | Resolved |
| P53-C3 | URL schemes were matched in lower case only | Schemes are found in an ASCII-lower-cased copy, which keeps byte offsets, and written back as given. The order is unchanged: redact, then reduce, then cut. | `urls_reduced_to_scheme_and_host`: `HTTPS://api.example/private?request_id=1 HtTp://h/x` becomes `HTTPS://api.example HtTp://h`. | Resolved |

Position 5 now holds: a run is judged only if the prompt was answered.
*Corrected in P54* ([astra-p54.md](astra-p54.md)): not yet for a deadline
reached while the session was already giving up on the response; nor, as
P55 found ([astra-p55.md](astra-p55.md)), for a deadline seen after Pi
had stopped without answering. It holds since the P55 fix.
On "captured logs" in C1: `SecretJson` logs nothing about a refused
body, so no log capture was added.

**Mutation checks.** All 18 of the script's mutations were rerun against
the changed code and all were detected. They are the 16 from the Task 18
commit and two new ones:
- C2, released settlement judged: `no_prompt_response_is_uncertain`.
- C3, schemes matched case-sensitively: `urls_reduced_to_scheme_and_host`.

C1 was checked by hand, with the old handler failing
`no_route_quotes_refused_input`.

**Verification.** On the build host: `cargo test --workspace`: 769
passed, 11 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. The 9 real-Pi tests passed again with Pi 1.4.0
in a loopback-only namespace with a synthetic key.
