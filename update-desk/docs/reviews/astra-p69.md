# GPT-6 Astra review P69: Task 20b Parts 2 and 3, P68 fixes

- **Review:** GPT-6 Astra, round P69 (2026-10-28), of the P68 fixes to
  Task 20b Parts 2 and 3, commit `7169d42` (`git diff 73d7058..7169d42`),
  and of the whole scope (`cddd62b..7169d42`), in its own worktree.
- **Verdict:** changes requested: 2 Medium (C1, C2), 1 Low (C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P69)

> **CHANGES REQUESTED**
>
> 1. **P69-C1 — Medium — `update-desk/crates/ud-web/static/app.js:759` — Session action continuations still cross navigation boundaries.**
>
>    A consent response unconditionally calls `openSession`, which creates a fresh token using the *currently selected* host. I reproduced this with the actual Discovery script: allow a consent in host A’s session, select B while the POST is pending, then resolve it. A’s session reappears under selected host B, with actionable controls.
>
>    Start and End have a related gap: they check the host before `await loadSessions(host)`, then open the old session without checking again. Old session-list buttons also remain usable while another host loads. List responses use host equality rather than generations, so A→B→A can accept stale results.
>
>    Additionally, line 690 marks settings loaded **before** checking whether the GET succeeded. Start is never visually disabled, and its guard admits a host after a failed settings load.
>
>    **Fix:** retain the originating host/session navigation generation across every action and every subsequent await; discard obsolete refreshes before initiating them. Clear or disable old session lists on navigation, validate returned session ownership, and mark settings loaded only on success. Disable both Save and Start until then. Add deferred-response tests of the actual handlers, including failed loads and A→B→A.
>
> 2. **P69-C2 — Medium — `update-desk/crates/ud-core/src/suggestion.rs:583` — Record IDs still have deterministic collisions.**
>
>    The readable and hashed branches share one namespace. For host `demo-local`, both formula names below produce exactly `demo-local-brew-python-3-12-f4baad8b`:
>
>    - `python@3.12`
>    - `python-3-12-f4baad8b`
>
>    This requires no hash collision. There is also a cross-lister collision: Homebrew formula `foo` and npm/pip package `brew-foo` produce `demo-local-brew-foo`, because other listers still use `record_id_for`.
>
>    `Store::add_suggestions` silently skips matching host/ID pairs; catalog screening also suppresses them. The original formula/cask example is fixed, but discovery can still silently lose installed packages.
>
>    **Fix:** use a consistently namespaced identity scheme across listers, incorporating host, package family and exact package identity into a sufficiently strong digest. Keep readable labels separate, or ensure readable and hashed representations cannot overlap. Test both examples through persistence and catalog screening.
>
> 3. **P69-C3 — Low — `update-desk/docs/reviews/astra-p68.md:73`; `update-desk/crates/ud-assistant/src/tools.rs:988` — The documentation-response cap claim is incorrect.**
>
>    The response notes say cutting documentation to 24 KiB keeps it under the 32 KiB response cap. JSON escaping invalidates that assumption: 24 KiB of quotation marks produces approximately 49 KiB before the generic cap. That cap can discard the closing untrusted marker for documentation too, not only exploration output.
>
>    **Fix:** correct the response notes and DESIGN qualification. To guarantee the documented wrapper, truncate based on the serialized response size while preserving the complete envelope, with escaping-heavy regression cases. Otherwise explicitly retain this as an unresolved limitation.
>
> Judgement on the requested points:
>
> 1. **C1–C3 resolution:** P68-C1 is resolved against the stated address policy; the mapped-IPv4 behavior and documentation agree. P68-C2 and P68-C3 are only partially resolved, as above. The 71-address table exists, although “both sides of every block” overstates its boundary coverage.
> 2. **Response matrix and other remarks:** The concrete implementation changes and added tests are present, but the C2/C3 “Resolved” statuses and corresponding DESIGN claims are premature. The budget qualification, installed-array ordering correction, byte-accounting explanation, and evaluation limitations match the code. Mutation totals, Rust results, real-Pi results and headed QA remain author-reported evidence; I did not independently verify their execution.
> 3. **Acceptance:** Task 20b Parts 2 and 3 cannot yet be accepted together. The reviewed documentation authority, resolver integration, redirect restrictions and session-budget paths reveal no additional blocking issue. Part 3 remains blocked by session targeting and identity collisions. The procedures and scoped router evaluation are otherwise consistent with REQUIREMENTS and DESIGN 7.7/7.8.
>
> **Verification:** Reviewed the fix commit and broader `cddd62b..7169d42` scope at HEAD `7169d42`. Discovery’s three Node tests, JavaScript syntax checks and `git diff --check` passed. Ran an in-memory reproduction using the actual Discovery handlers, plus translated ID and serialization reproductions. Cargo was unavailable; no Rust suite was run. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P69-C1 | Panel actions crossed host and session changes | The Discovery section's behaviour is now `DiscoveryController` (`static/discovery.js`); the page passes it an `api` that makes the requests and a `view` that draws. Every handler records the host and session generation it started for. After every wait it checks that they are still current, and stops otherwise; this covers a consent answer, adding an address, Start (after the request and after reloading the list), End (likewise), session lists and session views. Selecting a host clears the old session list and hides the open session. Settings count as loaded only when they load; Save and Start are disabled in the HTML and until then. A session is shown only if its `host_id` is the host on screen. | `crates/ud-web/tests/js/discovery.test.js`, 7 tests driving the real handlers with answers that arrive when the test says: late settings for another host, in both orders; A, B, A; a failed load (nothing saved or started); a consent answered after moving to host B (no reopen); Start and End after moving on; a late session list and another host's session; a late session after another is opened. Headed: the delayed-settings check and the Discovery walk-through again. | Resolved |
| P69-C2 | IDs still collided | Every listing's suggestion ID is the readable start of `{host}-{family}-{name}`, then always a 48-bit hash of the host, the family and the exact name, for npm, pip and dpkg as well as Homebrew. With no ID lacking the hash, a readable form cannot equal a hashed one, and other managers, families and hosts give other hashes. An assistant suggestion's ID stays `{host}-{name}`, because the model names its own record in an update step's effect. Matching a listing's ID would take reproducing the hash; DESIGN states this. | `exact_record_ids_keep_names_apart`: `python@3.12` against a formula named with its ID's tail; formula `foo` against npm's and pip's `brew-foo`; `@a/b-c` against `a-b-c`; hosts differing only past the cut; long names; every ID valid and at most 63 characters. `listers_never_share_an_id`: npm's `brew-foo`, `python-3-12` and `foo` with Homebrew's `foo` and `python@3.12`, five stored, and screened apart once npm's `brew-foo` is in the catalog. Tests that named lister IDs literally now compute them. | Resolved |
| P69-C3 | The response-cap claim was wrong | A shared `untrusted(origin, body)` builds the block for pages and exploration output alike. If the block, serialized as a JSON string, would exceed 30 KiB (`MAX_RESPONSE` less 2 KiB), the body is cut, marked `[cut]`, and the closing tag kept; `truncated` is set. `astra-p68.md` has a "Corrected in P69" note, and DESIGN states the rule. | `untrusted_block_keeps_its_closing_tag`: a page of 24 KiB of `"\` and a command's output of quotes and backslashes. Each ends in `[cut]\n</untrusted_source>`, fits the response cap, and is not replaced by the generic cut. | Resolved |

**On the other remarks:** the address table's coverage is stated as the
boundaries it lists. The real-Pi tests were not rerun this round: neither
the extension nor `assistant.md` changed.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 106 mutations, the earlier rounds' (five re-anchored to the
  new code, two P68 ID mutations dropped as no longer applicable) and 14
  for P69. All are detected except Part 1's two known equivalents. *Formulae
  without family* first failed to build against the new imports; it was
  re-anchored and is detected.
- **Mutations added for P69:**
  - *answer continues after leaving*;
  - *start continues after leaving*;
  - *end reopens after leaving*;
  - *failed load counts as loaded*;
  - *other host's session shown*;
  - *late lists shown*;
  - *hash without host*;
  - *hash without family*;
  - *readable ids without hash*;
  - *npm without family*;
  - *cut ignores escaping*.

  The re-anchored ones are *output not wrapped*, *late host answers
  shown*, *late sessions shown* and *formulae without family*. Writing
  them added two test cases: hosts differing only past the cut, and npm's
  `foo` beside Homebrew's `foo`.

**Corrected in P70** ([astra-p70.md](astra-p70.md)). The counts above
were wrong.
- **The run:** 106 mutations. P68's 97, less 5 removed (2 dropped for
  good: *lossy names not hashed* and *cut names not hashed*; 3 replaced:
  *output not wrapped*, *late host answers shown*, *late sessions
  shown*), plus 14 added: the 3 replacements and 11 new for P69, the 11
  listed. *Formulae without family* was re-anchored after the run. So 4
  were re-anchored, not 5, and 11 are new, not 14.
- **The two equivalents:**
  - *bound not checked before a line*, P65-C4 ([astra-p65.md](astra-p65.md),
    mutation checks): output-equivalent; it spares parsing a line once
    the matching bound is spent;
  - *deferred reservation*, P66-C2 ([astra-p66.md](astra-p66.md), mutation
    checks): the reservation's first statement is a write, which takes the
    write lock in either mode.

  They were first recorded in those rounds, not in Part 1's own record.

**Verification.** On the build host: `cargo test --workspace`: 900
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. Node: the extension's 6 tests, the panel's 9 and
Discovery's 7 pass. Headed: the delayed-settings check and the Discovery
walk-through, with no page errors and no overflow at 390 px.
