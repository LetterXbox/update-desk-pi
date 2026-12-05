# GPT-6 Astra review P124: Task 24a, no password by default

- **Review:** GPT-6 Astra, round P124 (2026-11-01), in its own worktree,
  of `git diff 8ae1a7c..b8a23a5`: the implementation of PLAN M8 Task 24a
  (DESIGN 14.13, owner decision 42). Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with five findings (P124-C1 to C5).
  No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`b8a23a5`.

---

## Part 1 — Review text (P124)

> **CHANGES REQUIRED**
>
> 1. **P124-C1 — High: password activation promotes the existing bearer token.**\
>    `update-desk/crates/ud-store/src/auth.rs:124`\
>    `enable_password` preserves both the open session ID and CSRF token. Someone who knows that pre-password cookie retains full access after activation, including recent authentication. This permits session fixation where an attacker plants their valid open-mode cookie in the owner’s browser—for example through another service on the same HTTP hostname, since cookies are not port-scoped.\
>    **Fix:** atomically replace the enabling session with fresh session and CSRF tokens and return its new cookie. The owner remains signed in, preserving the specified experience. Test that replaying the previous cookie fails.
>
> 2. **P124-C2 — High: deleted sessions retain live assistant streams.**\
>    `update-desk/crates/ud-web/src/auth.rs:601`, `update-desk/crates/ud-web/src/routes/assistant.rs:114`\
>    A second browser can subscribe to `/api/assistant/stream` in Open mode. Enabling the password deletes its database session, but the subscription discards session identity and continues receiving future assistant events indefinitely while drained. Thus activation does not fully end other browsers’ access, despite the design and README promise.\
>    **Fix:** bind subscriptions to session validity and terminate revoked subscriptions before delivering subsequent events. Add a test that opens another browser’s stream, enables the password, publishes an event, and verifies that browser receives no new data.
>
> 3. **P124-C3 — Medium: an old-password login can create a session after password replacement.**\
>    `update-desk/crates/ud-web/src/auth.rs:451`, `update-desk/crates/ud-web/src/auth.rs:485`\
>    Login reads the password hash before asynchronous verification, then unconditionally creates a session. The throttle releases inside the worker, before session creation. A possible interleaving is: verification against password A finishes; its request is delayed; the owner disables A and enables B; the delayed request inserts a valid session using its obsolete verification result. The new disable/enable workflow makes this previously immutable credential changeable.\
>    **Fix:** create password sessions transactionally only if the verified hash or authentication generation still matches. Add a barrier-controlled regression covering this interleaving.
>
> 4. **P124-C4 — Medium: automatic session creation has no effective flood bound.**\
>    `update-desk/crates/ud-store/src/auth.rs:92`, `update-desk/crates/ud-web/src/auth.rs:166`\
>    Every cookieless dynamic GET/HEAD creates a durable session. Sweeping sessions older than 12 hours does not limit a burst: all fresh rows remain, and each insertion scans `last_seen`, which has no index. Repeated requests therefore grow storage and increase database work. Cross-site GETs can also reach this allocation path without passing the mutation guards.\
>    **Fix:** bound session issuance/storage, reject excess issuance without evicting active owner sessions, and index or otherwise bound expiry work. Test sustained cookieless requests at a fixed clock; the current sweep test proves only removal of already-expired rows.
>
> 5. **P124-C5 — Medium: the named race and restart tests overstate their coverage.**\
>    `update-desk/crates/ud-web/tests/auth.rs:381`, `update-desk/crates/ud-web/tests/auth.rs:70`\
>    The race test uses Tokio’s default single-threaded test runtime. Its synchronous session checks/insertion and password-activation transaction cannot interleave on that runtime; Argon2 supplies a before/after window, not the critical database race. It also permits an empty collection of issued cookies.\
>    The restart helper merely duplicates startup’s realm selection against the still-running application. It neither reopens storage nor exercises production startup; the “proxy” portion changes a metadata string while continuing to serve Open mode.\
>    **Fix:** force both critical transaction orderings with synchronized concurrent execution, and exercise actual stop/reopen/start behavior—including real proxy configuration changes. Retain these existing tests as supplementary coverage.
>
> Non-blocking observations: the transactional owner check correctly protects automatic session creation; the shared recent-auth helper includes the Settings key-rebinding path; existing password rows remain authoritative; and CLI reset takes the state lock. I found no private material in the diff. README/UI mode descriptions otherwise match the intended behavior.
>
> This review was **read-only, with no network requests**. No files were created or edited, and no compilation or tests were run. The reported build-host results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted.

| Finding | Response | Where |
|---|---|---|
| P124-C1 Planted cookie | Turning the password on deletes every session, the enabling one included, and creates a fresh session ID and CSRF token (`auth_at` now) in one immediate transaction; `POST /api/auth/password` returns the new cookie. Test `planted_cookie_refused_after_activation`: the old cookie gets `/login`, 401 and 403; the new one works. | `ud-store/src/auth.rs`, `ud-web/src/auth.rs`; DESIGN 14.13 |
| P124-C2 Streams | Each assistant stream is bound to its session and checks it before every event and keep-alive (the stream's own keep-alive, default 15 s, replaces axum's), ending with no further data once the session is gone. Tests `stream_ends_when_its_session_ends` and `idle_stream_ends_when_its_session_ends`, plus unit tests in `sse.rs`. It is the only long-lived HTTP stream. | `ud-web/src/sse.rs`, `routes/assistant.rs`, `assistant.rs` |
| P124-C3 Stale verification | Sign-in and re-authentication go through store calls that, in one immediate transaction, require the stored hash to equal the verified one, else 401. Tested at store level and with a forced web-level interleaving (verify against A, then A off and B on), plus re-authentication during turn-off. | `ud-store/src/auth.rs`, `ud-web/src/auth.rs` |
| P124-C4 Session flood | Migration 0027 indexes `sessions(last_seen)`. Automatic sessions: at most 30 new a minute (in memory) and 1000 live (checked in the transaction); beyond that 429, with no eviction. Another site's non-navigation request gets 403 and no session (a pass-through would redirect-loop); navigations and requests without Fetch Metadata still get one. Proxy issuance is left unbounded: only requests carrying the proxy secret reach it, so a bound could only lock out the owner. Tests `automatic_sessions_bounded_and_existing_kept`, `cross_site_subresource_gets_no_session`. | migration 0027, `ud-web/src/auth.rs`; DESIGN 14.13 |
| P124-C5 Test strength | The race test runs on a 4-thread runtime and requires both sets non-empty; `activation_and_first_visit_in_both_orders` forces both orderings over HTTP with test hold points, and a store-level test forces them on real threads with barriers. The startup realm choice is one function, `AppState::with_auth`, used by `main.rs`; the restart test stops the server, reopens the store, runs it and starts a new app, covering unchanged mode, password then restart, reset, and a real proxy configuration. | `ud-web/src/lib.rs`, `update-desk/src/main.rs`, tests |

### Notes

- Unused unchecked store calls (`mark_session_auth`, `expire_sessions`)
  were removed; `create_session` remains for tests only.
- Browser tests still need Playwright and were skipped on the build host.

### Verification

On the build host: `cargo clippy --locked --workspace --all-targets -- -D
warnings` clean; `cargo test --locked --workspace --no-fail-fast` 1242
passed, 0 failed, 13 ignored (the existing environment-gated tests); the new
auth, stream and store tests passed three further runs. A search of the
changed files found no private host names, addresses, account names, thread
ids or local paths.
