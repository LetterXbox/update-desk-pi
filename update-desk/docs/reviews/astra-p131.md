# GPT-6 Astra review P131: the Task 24a P129 fixes

- **Review:** GPT-6 Astra, round P131 (2026-11-01), in its own worktree,
  of `git diff 4c6271f..44d4ea4`: the answers to P129 on Task 24a. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with one Low non-blocking wording note
  (P131-C1). P129-C1 to C3 and P124-C4 resolved. No private detail was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`44d4ea4`.

---

## Part 1 — Review text (P131)

> **ACCEPTED** — no blocking defects found in `4c6271f..44d4ea4`.
>
> 1. **P131-C1 — Low, non-blocking: clarify session-cap recovery wording.**\
>    `update-desk/crates/ud-web/src/auth.rs:39`\
>    Closing a tab does not delete its server-side session, and tabs can share a session. “Close unused browser tabs” can suggest immediate recovery. Prefer: “Too many sessions. Unused sessions expire after 12 hours of inactivity.” The new 503 and stated expiry already resolve the substantive P129-C2 concern.
>
> Previous findings:
>
> - **P129-C1: resolved.** Both metadata headers must occur exactly once with the required values. Frame/embed/object requests are refused before issuance counting.
> - **P129-C2: resolved**, subject to the wording note above. Rate exhaustion returns 429; capacity exhaustion returns 503. The new password-login test exercises both exhausted limits.
> - **P129-C3: resolved.** The rewind removes the index and reverses migration 0028’s schema changes. Reopening genuinely exercises migration 0027 from schema 26, checking the index’s table, column and retained session.
> - **P124-C4: resolved** for the reported issuance, storage, expiry-index and cross-site frame defects.
>
> Ordinary top-level links—including new tabs and dashboard links—use `navigate`/`document`; no supported navigation regression was identified by inspection. Browsers omitting Fetch Metadata retain the existing fallback. The 403 bypasses handlers, CSRF middleware and error redaction, but contains only fixed text; outer security headers and request logging still run. Mutation checks remain intact.
>
> No private material was found in the diff.
>
> The review was **read-only, with no network requests**. No files were created or edited, no commits were made, and no compilation or tests were run. The reported clean clippy result and 1253 passed / 13 ignored tests were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

| Note | Response | Where |
|---|---|---|
| P131-C1 Cap wording | The 503 text is now Astra's suggestion: "Too many sessions. Unused sessions expire after 12 hours of inactivity." The test asserting it was updated. | `crates/ud-web/src/auth.rs`, `tests/auth.rs` |

Task 24a is accepted. The change is a string constant and its test
assertion; it was not built separately, and the next full workspace run on
the build host covers it.
