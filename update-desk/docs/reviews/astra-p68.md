# GPT-6 Astra review P68: Task 20b Parts 2 and 3

- **Review:** GPT-6 Astra, round P68 (2026-10-28), of Task 20b Part 2
  (documentation lookup) and Part 3 (Homebrew listing, the Discovery
  panel, the assistant's procedures, the weak-model evaluation), with the
  assistant panel fixes from headed QA: `git diff cddd62b..73d7058`
  (`f530f37`, `bf23114`, `dff6285`, `73d7058`), in its own worktree.
- **Verdict:** changes requested: 3 Medium (C1–C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P68)

> **CHANGES REQUESTED**
>
> 1. **P68-C1 — Medium — `update-desk/crates/ud-adapters/src/docs.rs:107`**\
>    The IPv6 predicate is a partial denylist, not a public-address test. It accepts `100::1` (discard-only), `2001:2::1` (benchmarking), `3fff::1` (documentation), and reserved space such as `4000::1`. Attacker-controlled metadata can name a domain resolving to these addresses, and `PublicResolver` will pass them to the connector. This contradicts DESIGN’s explicit exclusion of benchmarking, documentation and reserved ranges.
>
>    **Fix:** implement a conservative global-unicast policy with explicit special-purpose exclusions and table-driven boundary tests. Correct the documentation’s mapped-address claim too: the implementation intentionally accepts IPv4-mapped *public* addresses.
>
> 2. **P68-C2 — Medium — `update-desk/crates/ud-web/static/app.js:681`**\
>    Host loads can complete out of order. Select A, then B; if A’s response finishes last, A’s enablement, roots and denylist populate the form while B remains selected. Save submits those values for B, potentially widening B’s exploration authority unintentionally. I reproduced this using the actual `loadHost` function with deferred mock responses: selected host B displayed A’s enabled state and `/` root.
>
>    Session loading has the same stale-response risk, and asynchronous actions also refer to mutable `current`.
>
>    **Fix:** bind loaded state and submissions to a captured host/session identity, discard stale responses using request generations, and disable settings submission until the selected host has loaded. Apply equivalent protection to session views and action refreshes. Add an out-of-order-response regression test.
>
> 3. **P68-C3 — Medium — `update-desk/crates/ud-adapters/src/discovery.rs:267`**\
>    Appending `" (cask)"` to the display name does not guarantee distinct record IDs. Formula `foo-cask` and cask `foo` both become `demo-local-foo-cask` through `record_id_for`. Formulae are processed first; `Store::add_suggestions` silently skips the later cask as an existing unsaved ID. Once the formula is catalogued, screening can likewise hide the cask. Discovery therefore silently misses an installed app.
>
>    **Fix:** generate IDs from a distinct package-family identity and canonical package identity, with collision resistance retained after truncation. Keep display labels separate. Test this collision through screening and persistence, not just parser output.
>
> Judgement on the requested points:
>
> 1. **Documentation authority:** The resource-ID boundary is sound in the inspected call path. Model arguments cannot supply a URL or override a stored path. Extraction permits attacker-chosen *listed* resources, as designed; it does not authorize arbitrary subsequent URLs. Canonicalization rejects IP literals before they can bypass DNS. Redirects are disabled in the real client, relative `Location` values are resolved and canonicalized, and redirect targets are not automatically listed. DNS filtering uses the actual connection addresses, avoiding a separate-check/rebinding race. C1 remains necessary. The resource cap is atomically enforced; the owner route requires recent authentication and canonicalizes input.
>
> 2. **`in_session`:** No behavioural regression identified in binding, activity checks, reservation, retirement, cancellation settlement or logging. Documentation calls share those protections and record `moved:` outcomes appropriately. The byte accounting measures returned operation data, not downloaded page bytes.
>
> 3. **Page handling:** Content-type gating, whole-text redaction before the UTF-8-safe cut, and response-size enforcement are present. HTML conversion is appropriately described as a reading aid. Resource IDs outside the untrusted block are backend-issued handles, not additional authority; their URLs remain untrusted metadata. One limitation: the generic response cap can replace a large escaped response with truncated JSON text, so it does not guarantee preservation of the complete closing untrusted marker.
>
> 4. **Homebrew:** C3 blocks acceptance. The parser handles missing and irregular fields without obvious panics, but `.last()` establishes array order, not independently verified “newest” version ordering. Deferring `[explore.brew]` and its execution contract to Task 22 is reasonable and explicitly documented; the listing should not be represented as guaranteed offline.
>
> 5. **Discovery panel:** Server values use text rendering, with no live URL links. CSRF and recent-auth protections are wired through existing owner routes. C2 undermines reliable owner targeting. Consent and redirect actions also replace their focused buttons without restoring focus. The table wrappers are a reasonable overflow fix.
>
> 6. **Evaluation:** The router harness is an acceptable, documented substitution for testing these specific tool-boundary mistakes. It demonstrates rejection or stored unverified status for its scripted cases. The owner test exercises discovery, screening and acceptance directly; it does not verify the browser/HTTP owner workflow. It is not evidence that every semantically wrong package-manager choice is detectable.
>
> 7. **Procedures:** Broadly accurate, including unavailable supervision and documentation by ID. “Every call counts, refusals included” needs qualification: discovery listings use another tool path, and argument, binding and inactive-session refusals occur before reservation.
>
> 8. **Tests and claims:** Coverage addresses the principal boundaries, but misses C1–C3. Mutation totals and headed/real-Pi QA are recorded claims; I could not independently verify their execution or accounting from the inspected source. They should not substitute for the missing regression cases.
>
> **Verification:** Reviewed `cddd62b..73d7058` at HEAD `73d7058`, the requested requirements/design/plan sections, implementation and relevant tests. `node --check` and `git diff --check` passed. Ran network-free, in-memory reproductions of the UI race, ID collision and translated IPv6 predicate. Rust tooling was unavailable; no Rust suite was run. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P68-C1 | IPv6 was a partial denylist | `is_public` keeps only global unicast `2000::/3` for IPv6. Within it, `2001::/23` (IETF protocol assignments, Teredo and benchmarking among them), `2001:db8::/32`, `2002::/16` and `3fff::/20` are excluded. IPv4 also drops the 6to4 relay `192.88.99.0/24`. An IPv4 address carried in IPv6 is judged as that IPv4 address; DESIGN now says so, instead of claiming such addresses are dropped. | `only_public_addresses` is now a table of 71 addresses on both sides of every block, including `100::1`, `2001:2::1`, `3fff::1`, `4000::1`, `2001:200::1`, `2001:1ff:ffff::1` and `3fff:1000::1`. | Resolved |
| P68-C2 | Out-of-order answers could save one host's settings for another | `static/discovery.js` (`DiscoveryTargets`) tracks the selected host, a load generation for hosts and for sessions, and which host's settings are on screen. Late answers are dropped. Save and start use only the host whose settings loaded, and stay disabled until they do. Session views and every action take their session id from the loaded session, not mutable state. Starting, saving and ending check that their host is still selected before showing a result. After Allow, Refuse or Add this address, focus returns to the session's heading. | `crates/ud-web/tests/js/discovery.test.js` (3 tests): a late answer for host A after B is selected, in both orders; reselecting the same host; a late session answer after another is opened or the host changes. Headed check with demo-local's answer delayed 1.5 s: demo-remote stayed selected with its own settings, and Save was disabled while loading. | Resolved |
| P68-C3 | A formula and a cask could share an ID | Homebrew suggestions use `record_id_exact(host, family, name)`, with family `brew` or `cask`. The ID is readable (`{host}-brew-wget`) only when the name is plain lower-case letters and digits joined by single `-` and the whole fits in 63 characters. Otherwise it ends in a hash of the family and the exact name, since making it plain or cutting it could merge two names. Display names are unchanged. | `brew_formula_and_cask_never_share_an_id`: formula `foo-cask`, formula `foo`, cask `foo` and cask `cask-foo` give four IDs and four stored suggestions; with the formula `foo-cask` in the catalog, screening still keeps the cask `foo`. `exact_record_ids_keep_names_apart`: `python@3.12`, `python-3-12`, `python3.12`, `Python-3-12`, `libc++` and `libc` are all distinct, as are long names sharing their start. | Resolved |

**Corrected in P69** ([astra-p69.md](astra-p69.md)). Several statements
above were wrong.
- *P68-C2* was only partly resolved. Actions such as a consent answer,
  Start and End reopened a session after the owner had moved to another
  host. A failed settings load counted as loaded. Lists accepted a late
  answer for a host chosen again (A, B, A).
- *P68-C3* was only partly resolved. A readable ID could equal a hashed
  one (`python@3.12` and a formula named `python-3-12-f4baad8b`), and
  another lister's package (npm's `brew-foo`) could equal a formula's ID.
- *The response-cap remark* was wrong. Escaping can double a 24 KiB page,
  so the generic cap could cut documentation as well and lose the closing
  tag.
- *The address table* does not cover "both sides of every block"; it
  covers the boundaries listed.

**On the other remarks:**
- *`.last()` is array order:* DESIGN now says "the linked version, else
  the last one `installed` lists", not "newest".
- *"Every call counts":* `assistant.md` now says that every
  `ud_host_explore` and `ud_docs_fetch` call the session admits uses one
  operation, including one then refused. Listings use another tool.
- *The generic response cap:* a response over 32 KiB is returned as
  truncated JSON text, so the closing `</untrusted_source>` marker may be
  lost. Documentation pages are cut to 24 KiB before wrapping, which keeps
  them under the cap. Exploration results can still exceed it; that is
  unchanged from Part 1 and is noted for the release review.
- *Byte accounting* counts the data returned, not the bytes downloaded; the
  5 MiB fetch cap bounds the download.
- *The evaluation* covers the tool boundary and the owner's lister and
  accept path, not the browser workflow (headed QA covered that) or every
  semantically wrong choice of package manager.
- *Mutation totals and QA* are as recorded. The Discovery script's state
  now has unit tests, and its mutations run them.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 97 mutations, Parts 1–3's 88 and 9 for P68. All are detected
  except Part 1's two known equivalents.
- **Mutations added for P68:**
  - *non-global IPv6 public*;
  - *IETF block public*;
  - *3fff documentation public*;
  - *late host answers shown*;
  - *saved before loading*;
  - *late sessions shown*;
  - *formulae without family*;
  - *lossy names not hashed*;
  - *cut names not hashed*.

  The three Discovery mutations run the Node tests.

**Verification.** On the build host: `cargo test --workspace`: 898
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. Node: the extension's 6 tests, the panel's 9 and
Discovery's 3 pass. Real-Pi: 9 of 9, inside `unshare -rn` with loopback
only. Headed: the out-of-order check, and the Discovery walk-through
again (settings, refused and started sessions, a consent allowed,
addresses refused and added, the session ended, 390 px without overflow).
