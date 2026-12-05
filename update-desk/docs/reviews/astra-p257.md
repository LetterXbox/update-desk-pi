# GPT-6 Astra review P257: Task 28c Part A, owner decisions 52 and 62 (audit A-H1, A-M1, A-M2)

- **Review:** GPT-6 Astra, round P257 (2026-11-15), in its own worktree,
  of `git diff 11b94fb..03386fc`: view-only mode without a password, the
  one-time setup code, the `Host` check and the `--trusted-proxy` fix,
  made by Opus 5.5 through a helper session. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **accepted**, with no blocking findings and two low notes.
  No private operational material was found.
- **Responses:** none needed now. The coordinator queues P257-C1 and C2
  with the Lows of Task 28c Part C (decision 55).

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`03386fc`.

---

## Part 1 — Review text (P257)

> **ACCEPTED**
>
> Reviewed `11b94fb..03386fc` within the requested scope. No blocking concrete route found.
>
> - Deny-by-default covers non-POST mutations. I found no GET/HEAD, path-normalisation, SSE or alternate-router bypass. The assistant tool routers use separate authenticated Unix sockets.
> - Setup-code revalidation, consumption, password installation and session replacement share one immediate transaction, preventing concurrent successful consumption.
> - The Host gate checks URI authority and any Host header independently against the accepted authorities, including ports. No HTTP/2 or absolute-form bypass was identified by source inspection.
> - Allowed checks do not grant new update authority. Capability re-check preserves configured accounts and exploration roots; existing clicks retain their frozen enrolment. Stops narrow authority.
> - No password/proxy regression or private operational material was identified.
>
> Non-blocking notes, with references into `03386fc`:
>
> 1. **P257-C1 — Low — `POST /api/auth/password`: comparison is not constant-time.** `update-desk/crates/ud-store/src/auth.rs:93` delegates equality to SQLite. Fetching the single stored digest and comparing fixed-length digests with a constant-time primitive would address this. This is non-blocking because the comparison concerns SHA-256 digests of a random 128-bit code; I found no practical code-recovery route under the throttle and expiry.
>
> 2. **P257-C2 — Low — regression coverage for `GET /` and `POST /api/auth/password`.** The Host tests exercise HTTP/1 absolute-form requests, but not actual HTTP/2 `:authority` (`update-desk/crates/ud-web/tests/view_only.rs:605`). Setup-code reuse coverage is sequential (`update-desk/crates/ud-web/tests/view_only.rs:458`). Direct HTTP/2 cases and competing submissions using the same code would strengthen coverage; the inspected implementation handles these boundaries correctly.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
