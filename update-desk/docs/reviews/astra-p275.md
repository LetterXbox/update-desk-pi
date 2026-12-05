# GPT-6 Astra review P275: the P274-C1 fix

- **Review:** GPT-6 Astra, round P275 (2026-11-15), in its own worktree,
  of `git show 4286e30` (the answer to P274-C1) and of batch 3 as a whole
  (441985b, 4286e30). Code read only; nothing was compiled or run.
- **Verdict:** **changes required.** The Stop admission per redirect hop
  is answered, but the desk's own redirect loop differs from reqwest's
  former handling: some `Location` values (P275-C1, Medium) and the
  authentication carried across hops (P275-C2, Low).
- **Responses:** answered in 6a97ce2; confirmed at P276.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `4286e30`.

---

## Part 1 — Review text (P275)

> **CHANGES REQUIRED**
>
> 1. **P275-C1 — Medium — The replacement loop rejects previously followed `Location` values.**
>
>    **Evidence:** `update-desk/crates/ud-adapters/src/fetch.rs:257` decodes `Location` with `HeaderValue::to_str()`, which rejects non-ASCII bytes. The previous reqwest 0.13.5/tower-http implementation decoded UTF-8 bytes before resolving the URL. At `:266`, the new loop also rejects an explicitly empty `Location`, previously resolved against the current URL.
>
>    **Failure scenario:** A same-origin response redirects to `/café/version.json` using UTF-8 bytes. Previously, the client followed the percent-encoded target; now it returns `CrossOriginRedirect` without fetching the version. An empty redirect followed by a successful response likewise stops working. Both ordinary and admitted fetches are affected.
>
>    **Required change:** Preserve the previous decoding and resolution semantics: distinguish missing/invalid headers from valid empty references, decode valid UTF-8, and resolve before applying the origin and hop limits. Add regression tests for both cases through ordinary and admitted fetches, retaining admission before every dispatched hop. Correct the equivalence claim at `update-desk/docs/DESIGN.md:14665` if any divergence remains intentional.
>
> 2. **P275-C2 — Low — Rebuilding each hop changes authentication semantics.**
>
>    **Evidence:** `update-desk/crates/ud-adapters/src/fetch.rs:244` constructs a fresh `client.get(current.clone())` for every hop; `:268` checks origin but permits URL user information. Reqwest’s request builder extracts URL credentials into Basic `Authorization`. Its former redirect machinery copied existing headers without performing that extraction again.
>
>    **Failure scenario:** A credential-free URL redirects to `http://user:password@same-host/version.json`. The new implementation introduces Basic authentication that the former implementation did not introduce, potentially selecting a different response. Conversely, an initially authenticated fetch loses its authorization when redirected to an absolute same-origin URL without credentials.
>
>    **Required change:** Carry the initial request’s authentication/header state through redirects without deriving new authentication from redirect user information. Add tests inspecting the target’s received `Authorization`, including an absolute same-origin redirect. Preserve the existing cross-origin refusal.
>
> The **Stop-admission portion of P274-C1 is answered**: admission precedes each hop, refusal returns immediately and survives as the recorded `Halt`. The separate client disables pooling, HTTP/2 and reqwest retries; inspection of the pinned dependencies supports the claimed absence of hidden HTTP retries. The controlled test stores Stop before sending the redirect and checks no target request, `STOPPED_AFTER_CHANGE`, host uncertainty, quarantine and no recorded verification. The negative tests are sensitive to removing their respective checks.
>
> Scheme/host/effective-port comparison, default ports, non-HTTP rejection, ordinary relative redirects, GET/body behavior on 303, five-hop allowance, total timeout, TLS verification and proxy settings otherwise look sound. Cookies are not enabled. The admitted client’s HTTP/1.1 restriction is an explicit compatibility tradeoff. The revised admission-refusal wording and last-request limitation match the code.
>
> P274’s acceptance of P257-C1/C2 and the recorded Stop gaps stands. **Batch 3 (`441985b`, `4286e30`) is not yet acceptable because ordinary fetch behavior is not fully preserved.**
>
> Review only: no files changed, builds or tests run. Reported test and mutation results were not independently reproduced.

---

## Part 2 — Responses

- **C1 (Medium) and C2 (Low), answered in 6a97ce2.** The ordinary fetch
  is reqwest's own redirect handling again, as before 4286e30. The
  admitted fetch still follows hops itself (reqwest's redirect policy
  cannot call the run's borrowed Stop check: designer's call, accepted
  at P276), now decoding `Location` as UTF-8, resolving empty and
  relative references, carrying the first request's headers and adding
  no `Authorization` from a target's user information. The differential
  test `p275_the_admitted_fetch_follows_redirects_as_the_ordinary_one`
  compares both fetches; the remaining differences are listed in DESIGN
  14.5 instead of an equivalence claim.
