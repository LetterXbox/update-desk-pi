# GPT-6 Astra review P274: Task 28c batch 3

- **Review:** GPT-6 Astra, round P274 (2026-11-15), in its own worktree,
  of `git show 441985b` (P273-C1, P257-C1 and P257-C2). Code read only;
  nothing was compiled or run.
- **Verdict:** **changes required.** One Medium (P274-C1: an HTTP
  redirect is followed without asking the admission again). P257-C1 and
  P257-C2 are correct; the declared Stop gaps are acceptable recorded
  limits.
- **Responses:** C1 answered in 4286e30, completed in 6a97ce2 and 54764da (P275, P276); confirmed at P277.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `441985b`.

---

## Part 1 — Review text (P274)

> **CHANGES REQUIRED**
>
> 1. **P274-C1 — Medium — HTTP redirects bypass the new per-request admission.**
>
>    **Evidence:** `update-desk/crates/ud-adapters/src/admission.rs:159` checks admission once before delegating the entire fetch at `:162`. The production `ReqwestFetch` follows same-origin redirects internally at `update-desk/crates/ud-adapters/src/fetch.rs:121` and `:130`, without another admission check. Production supplies that fetch at `update-desk/crates/update-desk/src/main.rs:523`, carried into the run at `update-desk/crates/ud-web/src/pi_runs.rs:184`.
>
>    **Failure scenario:** An installed HTTP-version request is awaiting its response when the owner clicks Stop. The server returns a same-origin redirect. Reqwest sends the redirected request—and potentially further redirects—after Stop, without consulting the gate. This leaves P273-C1 incompletely answered despite fixing the metadata and registry paths.
>
>    **Required change:** Carry admission into the HTTP request-dispatch layer, checking each redirect hop and any internally retried request. Preserve ordinary checker behavior through unconditional admission, and propagate refusal through the existing recorded `Halt`. Add a controlled redirect test that stores Stop before releasing the first redirect response and asserts no request reaches the next endpoint, `STOPPED_AFTER_CHANGE`, host uncertainty and quarantine. Update the completion claim at `update-desk/docs/DESIGN.md:14575` and `update-desk/docs/PLAN.md:10398` accordingly.
>
> The remaining review conclusions:
>
> - **Metadata and registry readers:** The requested fix is sound. Helper hash checks, helper requests, subsequent batches and local in-process requests pass through admission. The inspected command transports introduce no additional dispatch bypass. A refused admission survives reader errors and timeout handling as the recorded `Halt` (`update-desk/crates/ud-exec/src/run.rs:2411`). Ordinary checker acquisition and evaluation remain unchanged.
> - **Stop during the final request:** No admission refusal is misreported as missing evidence. However, if Stop arrives during the final request and that request fails or times out, a failed verification step can still be recorded before the next run check observes Stop (`update-desk/crates/ud-exec/src/run.rs:2404`, `:2474`, `:3844`). The eventual run outcome remains stopped. The documented limitation is acceptable, but “never a failed version read” must be understood as referring to an **admission refusal**, not every read overlapping Stop.
> - **Declared exclusions:** Pre-start reads and the inventory after failed restoration remain genuine Stop gaps (`update-desk/crates/ud-exec/src/run.rs:4357`, `:3957`). I consider them acceptable separate, nonblocking limits for this scoped fix: no update has begun in the former; the latter preserves host uncertainty and quarantine. They do not support a blanket guarantee that no request starts after Stop. Pre-start registry reads also execute the registered version program.
> - **P257-C1:** Correct for supported store state. The query contains no submitted digest; every fetched digest receives `ct_eq`, and expiry is evaluated independently of matching. Issuance maintains the single-row invariant; consumption remains transactional. I found no remaining candidate-dependent SQL comparison of the setup digest. Throttle, expiry and single-use behavior are preserved.
> - **P257-C2 and gates:** The HTTP/2 tests verify the negotiated protocol and exercise authority rejection. The competing submissions are held after hashing and before the transactional store operation. `Gates::reached_by` is acceptable in the existing non-test seam: it adds no production call site or remotely accessible control.
> - **Test sensitivity:** By inspection, the negative P273 tests detect removal of their admission checks, and the registry run test detects losing `Halt` propagation. The HTTP/2 tests detect removing authority validation. The digest test at `update-desk/crates/ud-store/tests/auth.rs:352` would also pass with the old SQL equality implementation; it validates equality semantics, **not constant-time behavior**. Redirect admission is untested.
>
> Review only: no files changed, builds or tests run. Reported test and mutation results were not independently reproduced.

---

## Part 2 — Responses

- **C1 (Medium), answered in 4286e30.** Every fetcher gains
  `HttpFetch::get_admitted`, which asks the admission before each request
  it sends, redirect hops included; admitted fetches use a client with no
  idle connections, HTTP/1.1 only and no retries. Tests
  `p274_c1_a_stop_before_a_redirect_sends_no_request_to_its_target`,
  `p274_c1_without_a_stop_the_version_fetch_follows_its_redirect`,
  `p274_c1_each_redirect_hop_of_an_admitted_fetch_is_admitted` and
  `p274_c1_each_hop_of_an_admitted_checker_fetch_is_admitted`. The DESIGN
  wording now limits "never a failed version read" to a refusal of the
  admission and states the last-request limit. Review P275 found that the
  first answer changed the ordinary fetch's redirect handling; corrected
  in 6a97ce2 and 54764da, confirmed at P277.
