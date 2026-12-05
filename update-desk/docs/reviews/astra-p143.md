# GPT-6 Astra review P143: Task 27 Part A, the P142 fixes

- **Review:** GPT-6 Astra, round P143 (2026-11-01), in its own worktree,
  of `git diff ea89188..ed69cb9`: the fixes for review P142 of PLAN M8
  Task 27 Part A (enrolment accounts and the host capability record).
  Parts B to E were out of scope. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with one finding (P143-C1) and a
  non-blocking test note (C2). No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `ed69cb9`.

---

## Part 1 — Review text (P143)

> **CHANGES REQUIRED**
>
> 1. **P143-C1 — Medium:** `update-desk/crates/ud-adapters/src/capability.rs:246`\
>    The transport account’s login error still propagates arbitrary stderr. When SSH exits 255, `transport/ssh.rs:226` puts its last stderr line into `TransportError::Connect`; `routes/monitoring.rs:976` returns that text to the API and UI after redaction. Known secrets are masked, but private diagnostic text can survive. Enrolment’s preliminary identity probe has the same path. Thus P142-C3’s error-message protection remains incomplete.\
>    **Suggested fix:** retain the transport error class but use fixed messages for login-probe failures, including enrolment’s preliminary probes. Add fake-SSH coverage with private diagnostic text on stderr and exit 255, asserting it never reaches responses.
>
> 2. **P143-C2 — Low, non-blocking:** `update-desk/crates/ud-web/tests/capability.rs:719`\
>    The trust test covers replacement during probing and rejection at publication, but not the new **409 before any probe** when the recorded fingerprint is absent from `known_hosts`.\
>    **Suggested fix:** add that case and assert the SSH call log and persisted state remain unchanged.
>
> The roots/publication guards, pinned probe connections, shared-destination handling and `checker-8` rejection of older results otherwise look sound. The concurrency tests exercise real routes with explicit holds; I found no ordering dependence on arbitrary sleeps, lock-order regression, or private operational material in the diff.
>
> The review was **read-only**. No files were created, edited or committed; no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All items are accepted.

| Finding | Response | Where |
|---|---|---|
| P143-C1 Transport text in login errors | Every login failure now answers with its error class and a fixed message, never text that `ssh` or the login printed. A new `transport_message()` maps each transport error class to one fixed message. `remote()` uses it, which covers enrolment's key fetch, its quoting and identity probes, `check_identity` and the `known_hosts` updates. The capability probe's transport errors use it too, which covers enrolment confirmation and the re-check. A failed identity probe also gets a fixed message. New test `login_probe_failures_never_show_ssh_text`: the fake `ssh` makes a chosen probe command print synthetic private diagnostic text on stderr and exit 255. The test fails the quoting probe, the transport login's `id -un`, a per-user login's `id -un` and `date` this way, during both enrolment and a re-check. Each failure gives the right class and a fixed message. The text appears in no response, no Monitoring page and no database file (read as raw bytes). A failed enrolment publishes nothing, and a failed re-check keeps the earlier record. | `ud-web/src/routes/monitoring.rs`, `ud-web/tests/capability.rs`, `ud-web/tests/common/mod.rs` |
| P143-C2 Refusal before probing | New test `recheck_refused_before_probing_when_the_recorded_key_is_gone`. After enrolment, the desk's `known_hosts` first trusts a different key for the destination, then is emptied. Each re-check returns 409 and no probe runs: the ssh and probe call logs don't grow. The enrolment record, host key, identity, catalog revision and `known_hosts` contents are all unchanged. | `ud-web/tests/capability.rs` |

### Notes

- `monitoring_redaction.rs` used to expect the identity route to return the
  redacted transport text. It now expects the fixed message "Could not
  connect to the host." and checks that no host text appears.
- Discovery errors and the read helper's staging errors are not login
  probes. They keep their redacted transport text, as before.
- PLAN Task 27's P142 bullet gains one sentence naming the fixed messages
  and the two new tests. DESIGN is unchanged.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1379 passed, 0 failed,
  13 ignored (the existing environment-gated tests).

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
