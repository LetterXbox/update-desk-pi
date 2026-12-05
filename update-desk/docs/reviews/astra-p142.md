# GPT-6 Astra review P142: Task 27 Part A, accounts and the capability record

- **Review:** GPT-6 Astra, round P142 (2026-11-01), in its own worktree,
  of `git diff 8052cbd..ea89188`: PLAN M8 Task 27 Part A, namely per-user
  logins at enrolment, the host capability record with its re-check route,
  the account-home backup check and per-user facts read through verified
  logins. Parts B to E were out of scope. Code read only; the reviewer did
  not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P142-C1 to C3)
  and a non-blocking test note (C4). No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `ea89188`.

---

## Part 1 — Review text (P142)

> **CHANGES REQUIRED**
>
> 1. **P142-C1 — High:** `update-desk/crates/ud-web/src/routes/monitoring.rs:1024`\
>    A slow capability re-check can restore exploration roots the owner just removed. It snapshots roots before probing, but the final guard checks only host-card changes. A concurrent discovery PUT can save narrower roots; the older re-check can then finish later and publish its original, wider roots. Observation timestamps do not prevent this because they are taken near probe completion.\
>    **Fix:** compare the captured enrolment revision under the write guard and reject/retry stale writes, including enrolment confirmation. Add a controlled concurrency test proving a re-check cannot undo a root restriction.
>
> 2. **P142-C2 — High:** `update-desk/crates/ud-web/src/routes/monitoring.rs:1016`\
>    Re-checks capture a fingerprint but probe through the mutable shared `known_hosts`, unlike enrolment confirmation’s temporary trust file. Concurrent key enrolment can replace that file between probe commands, allowing facts acquired under the new key to be recorded against the old fingerprint. Key enrolment does not advance `host_ops`; this also affects host IDs sharing a destination.\
>    **Fix:** pin every probe connection to temporary trust matching the captured fingerprint, and verify that the host’s recorded trust remains unchanged before publishing. Test concurrent key replacement, including shared destinations.
>
> 3. **P142-C3 — Medium:** `update-desk/crates/ud-adapters/src/checker.rs:1840`\
>    Another login’s successful `id -un` output is retained verbatim in `LoginFact.reads_as`, including mismatched or malformed output. `input_json` then serializes it directly into stored checker evidence without invoking the available redactor. A login returning a saved secret or private diagnostic text therefore persists it even though identity verification fails.\
>    **Fix:** retain only a validated, secret-free account name; represent other responses as unavailable or a fixed mismatch status. Add a test asserting synthetic secret-bearing output never reaches serialized evidence.
>
> 4. **P142-C4 — Low, non-blocking test note:** `update-desk/crates/ud-web/tests/capability.rs:101`\
>    The route tests provide useful fixture-based coverage, but do not directly cover a responding manager with lingering disabled, a home containing a saved secret, or preservation of already-saved per-user logins when the switch is off. Add these cases to protect the documented distinctions.
>
> The review was **read-only**. No files were created, edited or committed; no compilation, tests or network requests were performed. I found no private operational material in the additions reviewed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted.

| Finding | Response | Where |
|---|---|---|
| P142-C1 Stale re-check | A new in-process counter, `capability_ops`, moves on every capability record written, every discovery-settings save (now taken under the host-edit lock, with or without the switch) and every key enrolment, and is changed and compared only while that lock is held. A re-check and an enrolment confirmation read it before they read anything and compare it under the write lock; if it moved they return 409 ("re-check it again" or "enrol it again"), save nothing and do not retry. Test `slow_recheck_cannot_restore_narrowed_roots` holds the re-check's last probe command while a discovery PUT narrows the roots: the re-check is refused and the narrower roots stay; a second phase does the same during an enrolment confirmation. | `ud-web/src/lib.rs`, `ud-web/src/routes/monitoring.rs`, `ud-web/src/routes/discovery.rs`, tests |
| P142-C2 Shared trust | A re-check of an SSH host probes through a private `known_hosts` holding only the key that matches the recorded fingerprint, through the same temporary-file mechanism as enrolment confirmation (now one helper, `trust_file`). If that key is no longer trusted it returns 409 before any probe runs. Under the write lock it checks that the recorded fingerprint is unchanged, and a key enrolment for any host moves the counter, which covers host ids sharing a destination. Test `recheck_probes_only_through_the_recorded_key` uses a second host id on the same destination: a key switch during a held re-check makes its later commands fail on the host key, a re-enrolment of the twin during a held re-check makes the write 409, and the trusted-key log shows each connection trusted only its own key. | `ud-web/src/routes/monitoring.rs`, `ud-adapters/src/capability.rs`, tests |
| P142-C3 Login output stored | `LoginFact` now holds a fixed status, `LoginState` (`reads_as_account`, `mismatch`, `unavailable`, `no_login`), never what the login printed; `reads_as_account` needs a valid account name exactly equal to the expected one. The transport account's own `id -un` is likewise kept only when it is a valid account name holding no saved secret, and probe error messages no longer quote login output. Test `login_output_is_never_stored`: a login printing a banner with a synthetic token stores only `"state":"mismatch"`. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs`, `ud-adapters/src/capability.rs`, tests |
| P142-C4 Test gaps | New tests: `user_manager_without_lingering_does_not_count` (a responding manager with lingering off does not count, and does once lingering is on); `home_with_a_saved_secret_is_never_stored` (homes recorded as unknown; the secret appears in neither the response, the page nor the database file read directly); `saved_logins_kept_without_the_switch` (saved per-user logins survive a host edit without the switch whether `accounts` is omitted, empty or replaced). The shared fake `ssh` can now hold one probe command. | `ud-web/tests/capability.rs`, `ud-web/tests/common/mod.rs` |

### Notes

- `CHECKER_VERSION` moves from `checker-7` to `checker-8`, since the stored
  login fact changed shape; earlier results read as unreadable until each
  card is checked again.
- The counter lives in memory. It guards races within one running desk,
  which is where a re-check and a concurrent edit can meet.
- PLAN Task 27 "As built (Part A)" gains a P142 bullet and the new tests;
  DESIGN is unchanged.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1377 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
