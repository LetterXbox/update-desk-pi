# GPT-6 Astra review P129: the Task 24a fixes

- **Review:** GPT-6 Astra, round P129 (2026-11-01), in its own worktree,
  of `git diff a0010ca..b50b5af`: the answers to P124 on Task 24a. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one Medium finding (P129-C1) and
  two Low notes (C2, C3). P124-C1, C2, C3 and C5 resolved; C4 partly
  resolved. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`b50b5af`.

---

## Part 1 — Review text (P129)

> **CHANGES REQUIRED**
>
> 1. **P129-C1 — Medium: iframe navigations bypass the cross-site issuance guard.**\
>    `update-desk/crates/ud-web/src/auth.rs:201`\
>    `Sec-Fetch-Mode: navigate` also describes iframe/frame requests; it does not prove a top-level navigation. Another website can repeatedly load hidden frames and allocate sessions without reading responses. CSP and `X-Frame-Options` prevent rendering, but allocation has already happened.
>
>    This can exhaust the global 30-per-minute allowance and, with sustained requests, the 1000-session cap. An Open-mode owner without a live cookie then receives 429. Existing sessions remain usable; Password-mode login bypasses these limits.
>
>    **Suggested fix:** require a single `Sec-Fetch-Dest: document` alongside `Sec-Fetch-Mode: navigate` for the cross-origin navigation exception. Test `iframe` and `frame` rejection, absence of `Set-Cookie`, and preservation of issuance capacity; retain genuine top-level navigation coverage.
>
> P124 disposition:
>
> - **C1 — Resolved.** Activation atomically replaces every session, generates fresh ID/CSRF values, and returns the replacement cookie. The Settings handler reloads the page afterward.
> - **C2 — Resolved.** Revoked sessions are checked before events, resets and keep-alive comments. Idle streams terminate at their next keep-alive check.
> - **C3 — Resolved.** Login and re-authentication commit only against the currently stored hash, inside immediate transactions.
> - **C4 — Partially resolved.** Issuance/storage bounds, non-eviction and the expiry index address unbounded growth. The browser-driven allocation gap above remains.
> - **C5 — Resolved for the reported defects.** Forced orderings and non-vacuous supplementary coverage replace the previous weak race evidence. Restart coverage stops the server, reopens storage and uses production realm selection. The proxy portion exercises real configuration and realm binding, although it does not serve HTTP through that restarted proxy configuration.
>
> Non-blocking notes:
>
> 2. **P129-C2 — Low: the full-cap response gives misleading recovery advice.**\
>    `update-desk/crates/ud-web/src/auth.rs:267`\
>    “Try again in a minute” also covers 1000 live sessions. Waiting a minute need not help; untouched rows can remain for approximately 12 hours, and active rows longer. Distinguish rate exhaustion from storage-cap exhaustion and describe recovery accurately. Add coverage proving password login still works with exhausted issuance and a full session table.
>
> 3. **P129-C3 — Low: migration coverage does not demonstrate upgrading without the index.**\
>    `update-desk/crates/ud-store/src/migrations/0027_session_last_seen.sql:4`\
>    `IF NOT EXISTS` is harmless for the expected schema, but the rewind fixture retains the new index. Add a version-26 upgrade case without it and assert its indexed column. Prefer correcting rewind fixtures over making production migration behavior accommodate them.
>
> I found no legitimate supported flow broken by the new non-navigation 403, no production activation path for the test gates, and no additional keep-alive regression. Proxy issuance remains intentionally unbounded. No private material was found in the diff.
>
> The review was **read-only, with no network requests**. No files were created or edited, and no compilation or tests were run. The reported clippy and 1242-test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted.

| Finding | Response | Where |
|---|---|---|
| P129-C1 Frames | Another site's request gets a session only with exactly one `Sec-Fetch-Mode: navigate` and exactly one `Sec-Fetch-Dest: document`. Iframe, frame, embed and object loads, a navigation without a destination, and repeated headers get 403 and no session, before the per-minute count is touched. Same-origin, `Sec-Fetch-Site: none` and requests without Fetch Metadata still get one. `cross_site_subresource_gets_no_session` sends three rounds of every refused case, then shows the minute's 30 sessions are still available, the 31st gets 429, and a genuine top-level navigation gets a session. | `ud-web/src/auth.rs`, `tests/auth.rs`; DESIGN 14.13 |
| P129-C2 Refusal text | Per-minute limit: 429 "Too many new sessions. Try again in a minute." Live-session cap: 503 "Too many open sessions. Close unused browser tabs or wait; idle sessions expire after 12 hours." Test `login_not_subject_to_automatic_session_bounds`: with both exhausted, password sign-in still works. | `ud-web/src/auth.rs`, `tests/auth.rs`; DESIGN 14.13 |
| P129-C3 Migration 0027 | A plain `CREATE INDEX` again (0027 never shipped). The schema-25 rewind fixture drops the index first; new `migration_0027_indexes_session_last_seen` rewinds to schema 26 without the index and confirms it exists on `sessions(last_seen)` after reopening, with the stored session kept. | migration 0027, `ud-store/tests/auth.rs`, `tests/enrolments.rs` |

### Verification

On the build host: `cargo clippy --locked --workspace --all-targets -- -D
warnings` clean; `cargo test --locked --workspace --no-fail-fast` 1253
passed, 0 failed, 13 ignored (the existing environment-gated tests). A
search of the changed files found no private host names, addresses, account
names, thread ids or local paths.
