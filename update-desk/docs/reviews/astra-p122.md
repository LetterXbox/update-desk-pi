# GPT-6 Astra review P122: Task 24, plain HTTP on a LAN address

- **Review:** GPT-6 Astra, round P122 (2026-11-01), in its own worktree,
  of `git diff 252fe9d..588d27e`: the implementation of PLAN M8 Task 24
  (DESIGN 14.8). Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **accepted**, with two Low non-blocking notes (P122-C1, C2)
  on test coverage. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`588d27e`.

---

## Part 1 — Review text (P122)

> **ACCEPTED** — no blocking findings in `252fe9d..588d27e`.
>
> Task 24 is implemented correctly. Non-loopback HTTP binds reach the listener; wildcard binds still require `--origin`. Startup and first-run setup URLs use the configured origin. Cookie attributes, Origin validation, and optional-but-checked `Sec-Fetch-Site` handling remain correct. `--auth proxy` retains its separate loopback restriction. I found no additional security regression beyond decision 34’s accepted transport exposure. README wording is accurate, and the diff contains synthetic examples rather than private material.
>
> Non-blocking notes:
>
> 1. **P122-C1 — Low — `update-desk/crates/update-desk/tests/serve.rs:20`**\
>    `free_port()` releases its loopback reservation before the child binds all interfaces. Another listener can claim the port, causing an intermittent failure. Because the startup line precedes the actual bind and the response assertion accepts any 2xx/3xx, a competing HTTP listener could also produce a false pass. Prefer an OS-assigned port reported after binding; otherwise capture startup errors, detect child exit, retry confirmed port collisions, and validate an application-specific response. The kill-and-wait guard correctly handles normal completion and panic cleanup.
>
> 2. **P122-C2 — Low — `update-desk/crates/ud-web/tests/auth.rs:247`**\
>    The LAN test’s `cross-site` case also has an invalid Origin, so it exercises Origin rejection before Fetch Metadata validation. All successful LAN requests supply `Sec-Fetch-Site`, although browsers commonly omit it over non-loopback HTTP. Add valid-LAN-Origin cases with the header absent (accepted) and `cross-site` (403). Existing generic CSRF tests cover both behaviors, so this is a coverage improvement, not a production defect.
>
> The review was **read-only with no network requests**. No files were created or changed; no compilation or Rust tests were run. The reported build-host results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

Both notes are taken.

| Note | Response | Where |
|---|---|---|
| P122-C1 Port race | The proc test now retries up to five ports, detecting a child that exits before or after its startup line (the bind failing), and checks a response only Update Desk gives: `GET /` returns 200 with a `ud_session` cookie without `Secure` and the page's CSRF meta tag. A competing listener can no longer pass it. (Since Task 24a, the first visit gets a session, so the test reads `/`.) | `crates/update-desk/tests/serve.rs` |
| P122-C2 LAN Fetch Metadata | `cross_origin_post_still_refused_on_lan_bind` adds the configured LAN origin with `Sec-Fetch-Site: cross-site` and `same-site`, both refused. The absent-header case with a valid LAN origin is `lan_change_without_fetch_metadata_accepted`, added in Task 24a. | `crates/ud-web/tests/auth.rs` |

### Verification

On the build host, `cargo test -p ud-web --test auth -p update-desk --test
serve` (and the Task 24a proc tests in the same run): 25 passed, 0 failed.
A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
