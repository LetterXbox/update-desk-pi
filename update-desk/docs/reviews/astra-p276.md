# GPT-6 Astra review P276: Task 28c batch 3 accepted, with one Low

- **Review:** GPT-6 Astra, round P276 (2026-11-15), in its own worktree,
  of `git show 6a97ce2` (the answer to P275) and of batch 3 as a whole
  (441985b, 4286e30, 6a97ce2). Code read only; nothing was compiled or
  run.
- **Verdict:** **accepted with changes.** P275-C1 and C2 are answered and
  the ordinary fetch is restored; batch 3 is acceptable once P276-C1
  (Low: which failure wins when a redirect breaks both the hop limit and
  the scheme rule) is corrected.
- **Responses:** answered in 54764da; confirmed at P277.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `6a97ce2`.

---

## Part 1 — Review text (P276)

> **ACCEPTED WITH CHANGES**
>
> 1. **P276-C1 — Low — Redirect failure precedence still differs from reqwest, contrary to the documentation.**
>
>    **Evidence:** `update-desk/crates/ud-adapters/src/fetch.rs:302` rejects non-HTTP(S) targets before checking the redirect count at `:306`. The restored ordinary policy checks the count first at `:184`. In the pinned reqwest 0.13.5 source, that custom policy runs before scheme validation. `update-desk/docs/DESIGN.md:14707` incorrectly describes “scheme first” as reqwest’s ordering. The differential cases at `update-desk/crates/ud-adapters/tests/upstream.rs:1341` test excess redirects and FTP separately.
>
>    **Failure scenario:** After five followed redirects, a sixth response points to `ftp://example.test/version`. Ordinary `get` returns `TooManyRedirects`; `get_admitted` returns `CrossOriginRedirect`. Neither dispatches the target, so this changes error classification, not credential safety or successful version evidence.
>
>    **Structural required change:** Preserve the ordinary policy’s decision ordering for every successfully resolved redirect target. Add a differential case combining the hop limit with a non-HTTP(S) target, and correct the code commentary and DESIGN ordering claim.
>
> P275-C1 and C2 are answered. UTF-8 and empty `Location` values resolve correctly; initial authentication survives absolute same-origin redirects, while target userinfo creates no new Authorization. The differential assertions are sensitive to the four reported regressions by inspection.
>
> The ordinary request path is restored. I verified that its policy/client setup and the extracted `answer()` body match `b3b7354` verbatim. Admission remains immediately before each admitted dispatch, with refusal propagated through the recorded `Halt`.
>
> The remaining transport differences are acceptable: HTTP/1.1, fresh connections, no retries, and per-hop timeouts inside the total bound. For HTTP/1.1 without proxies, the pinned dependencies derive Host without userinfo and send an origin-form request target; stripping redirect userinfo introduces no identified credential-forwarding or version-read defect.
>
> The designer’s lifetime argument holds for directly capturing the existing callback: it borrows both the store and the local refusal slot (`update-desk/crates/ud-exec/src/run.rs:2389`). It does not establish that library-owned redirect traversal is impossible—a scoped admission boundary could retain library traversal—but I do not require an architectural rewrite for this round.
>
> **Batch 3 (`441985b`, `4286e30`, `6a97ce2`) is acceptable subject to P276-C1’s correction.** P274/P275’s accepted security and Stop conclusions stand. Documentation otherwise matches the implementation.
>
> Review only: no files changed, builds or tests run. The reported 2,533 passing tests and mutation results were not independently reproduced.

---

## Part 2 — Responses

- **C1 (Low), answered in 54764da.** The admitted loop decides the hop
  count first, then the origin, as the ordinary policy does; the separate
  scheme check is removed, since another scheme is another origin. The
  differential test gained a sixth redirect to `ftp:`, to another host
  and with no `Location`; the code comment and DESIGN are corrected.
  Confirmed at P277.
