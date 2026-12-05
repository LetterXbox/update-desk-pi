# GPT-6 Astra review P70: Task 20b Parts 2 and 3, P69 fixes

- **Review:** GPT-6 Astra, round P70 (2026-10-28), of the P69 fixes to
  Task 20b Parts 2 and 3, commit `af19d8a` (`git diff 7169d42..af19d8a`),
  and of the whole scope (`cddd62b..af19d8a`), in its own worktree.
- **Verdict:** changes requested: 1 Medium (C1), 1 Low (C2), 1 Minor (C3).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P70)

> **CHANGES REQUESTED**
>
> 1. **P70-C1 — Medium — `update-desk/crates/ud-web/static/discovery.js:76`, `:97`, `:112`, `:139` — Session navigation and refresh still interfere with pending actions.**
>
>    Reproduced using the actual controller with deferred API responses:
>
>    - Begin a consent answer, then Refresh. Refresh increments `sessionGen` and can render the pre-consent snapshot. When the consent completes, `onSession` discards its result and performs no reload. The UI still offers consent controls although the action succeeded. End and Add have the same invalidation mechanism.
>    - Open session 2 while session 1 is displayed, then Refresh before Open resolves. Because `this.session` remains 1 until the response arrives, Refresh invalidates Open and restores session 1.
>    - Start a session, then open another session on the same host. Start checks only `sameHost`, so its continuation overrides the later navigation.
>
>    **Fix:** separate navigation generations from read-request ordering. Track the intended session when navigation begins; refresh must not change navigation identity. After a mutation completes on the still-selected session, invalidate older snapshots and fetch its current state. Check the originating navigation generation before Start automatically opens its result. Add deferred tests for these interleavings, including failed refreshes and concurrent actions.
>
> 2. **P70-C2 — Low — `update-desk/crates/ud-assistant/src/tools.rs:1035`, `:1042`, `:300` — Wrapper sizing precedes final redaction, so the closing tag is still not guaranteed.**
>
>    `untrusted` sizes the serialized block before `finish` redacts its contents again. Redaction is not necessarily size-preserving or idempotent.
>
>    For example, the accepted eight-character synthetic key `REDACTED` causes existing `[REDACTED]` markers to become `[[REDACTED]]` on the next pass. A translated reproduction using repeated, already-redacted exploration output produced a **30,751-byte response before `finish`**, expanding to **36,319 bytes after redaction**. The generic cap then returned truncated JSON text without `</untrusted_source>`.
>
>    The new escaping-heavy tests do not exercise this second-pass expansion.
>
>    **Fix:** enforce the serialized size of the complete response after final redaction, truncating only the untrusted body while retaining its envelope and sibling fields. Add a router-level regression with an active redactor that expands previously redacted output. Correct DESIGN’s “always kept” claim until that guarantee holds.
>
> 3. **P70-C3 — Minor — `update-desk/docs/reviews/astra-p69.md:71` — Mutation accounting is internally inconsistent.**
>
>    The report claims **14 new mutations**, but enumerates **11**; it claims **five re-anchored mutations**, but names **four**. Its reference to “Part 1’s two known equivalents” also points to a section that does not identify those equivalents.
>
>    **Fix:** reconcile the counts, enumerate the missing entries or correct the totals, and identify the two equivalents with an accurate reference. The committed report does not currently substantiate the stated accounting.
>
> Judgement on points 1–3:
>
> 1. **C1–C3 resolution:** P69-C1 is partially resolved: host changes, failed settings loads, and returned-session ownership are handled, but the remaining session races above prevent closure. P69-C2’s deterministic lister collisions are resolved: all five families use a consistently hashed identity containing host, family and exact name, with valid bounded IDs for valid host inputs. The 48-bit suffix provides probabilistic collision resistance, not guaranteed uniqueness; DESIGN and the function comment should qualify their absolute claims. Assistant-generated IDs still share the namespace, as documented. P69-C3 fixes escaping-based sizing but remains incomplete after final redaction.
>
> 2. **Response matrix and corrections:** The principal code changes and named tests exist. The P68 correction accurately acknowledges the earlier mistakes. P69’s C1/C3 “Resolved” statuses and corresponding DESIGN guarantees are premature. Mutation accounting needs reconciliation; Rust, clippy, mutation execution and headed-QA results remain author-reported evidence.
>
> 3. **Acceptance:** **Task 20b Parts 2 and 3 cannot yet be accepted together.** Review of the broader `cddd62b..af19d8a` scope against REQUIREMENTS and DESIGN 7.7/7.8 found no additional blocking issue in resource-ID authority, public-address resolution, redirect handling, session budgeting, product procedures or the explicitly scoped router evaluation. The remaining session-state and wrapper defects need correction.
>
> **Verification:** Reviewed at HEAD `af19d8a`. All seven Discovery Node tests, `app.js` syntax checking and whole-scope `git diff --check` passed. Ran additional in-memory controller reproductions and a translated serialization/redaction reproduction. Cargo was unavailable; no Rust suite was run. No files were modified, no network requests were made, and no prohibited directories were read.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P70-C1 | Refresh and navigation interfered with actions | `DiscoveryController` keeps navigation and read ordering apart. Choosing a host or opening a session increments `nav` and sets the intended session as navigation begins. Refresh reads the intended session again without navigating. Reads are numbered: a snapshot is drawn only if `nav` is unchanged, it is newer than the last one drawn, and it is not older than a floor. Two things raise the floor: an action completing on the session (its reload is then newer than any read before) and choosing a host. An action runs only on the session shown, when it is also the intended one, and reports and reloads only if the owner has not navigated meanwhile. Start opens its session only if `nav` is unchanged. End reloads the list and the session through the same path. | `discovery.test.js`, 17 tests (10 new): a refresh answered before an action completes; a refresh older than an action's reload, and older than its failed reload; refresh while a session opens; Start overtaken by another session; a failed refresh followed by an action; two actions at once; no action while another session opens; a session opening when another host is chosen; two reads out of order. Headed: the delayed-settings check and the Discovery walk-through again. | Resolved |
| P70-C2 | Final redaction could undo the size fit | `finish` redacts the whole response, then, if it is over the cap and holds a complete untrusted block, `refit_untrusted` cuts only the block's body until the response fits. The envelope (`[cut]`, closing tag) and the other fields are kept, and nothing is redacted again: the text is already redacted and a cut keeps a prefix. The generic cut remains for other responses. DESIGN now describes the two steps. | `untrusted_block_fits_after_the_final_redaction`: a saved key `REDACTED` and command output of 4000 saved keys, so the first redaction writes `[REDACTED]` and the final one `[[REDACTED]]`. The response fits, keeps the closing tag and holds no key. Without the refit, this test fails. | Resolved |
| P70-C3 | P69's mutation counts were inconsistent | `astra-p69.md` has a "Corrected in P70" note. It covers 4 re-anchored, 11 new, 2 dropped and 3 replaced, and names the two equivalents with their rounds (P65-C4, P66-C2). | — | Resolved |

**On the other remarks:** the 48-bit hash is now described as making a
collision improbable, not impossible, in DESIGN and in the function's
comment.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 112 mutations, P69's 106 with seven of its controller
  mutations re-anchored, and seven added:
  - *no refit after redaction*;
  - *refresh navigates*;
  - *old snapshots drawn*;
  - *no floor after an action*;
  - *no floor on host change*;
  - *start opens after navigation*;
  - *action while another session opens*.

  107 are detected.
- **Survivors:**
  - Two are the known equivalents: *bound not checked before a line*
    (P65-C4, [astra-p65.md](astra-p65.md)) and *deferred reservation*
    (P66-C2, [astra-p66.md](astra-p66.md)).
  - Two pairs are layers, each half surviving alone because the other
    covers it. Each pair was also removed together, one at a time:
    - *late sessions shown* with *no floor on host change* (a session read
      that finishes after another host is chosen): the Node tests fail;
    - *cut ignores escaping* with *no refit after redaction*:
      `untrusted_block_keeps_its_closing_tag` and
      `untrusted_block_fits_after_the_final_redaction` fail.
- **Test fixes found while writing the mutations:**
  - *Old snapshots drawn* and *action while another session opens* first
    survived. The tests then lacked two reads answered out of order, and
    one awaited the action, so the mutant hung the test rather than
    failing it.
  - The runner now counts a cancelled Node test as detected.

**Corrected in P71** ([astra-p71.md](astra-p71.md)). The accounting
above was wrong in three ways.
- **Totals:** the run had 112 mutations: P69's 106, less *end reopens
  after leaving* (dropped, because End then ran through the same
  continuation as the other actions), plus the 7 listed. Of those,
  107 were detected and 5 survived alone.
- **The 5 survivors:**
  - two equivalents: *bound not checked before a line*, *deferred
    reservation*;
  - *late sessions shown* and *no floor on host change*, each covering the
    other;
  - *cut ignores escaping*, which survives alone because the refit after
    redaction also fits escaped text.
- ***No refit after redaction* is not a surviving layer.** It is
  detected alone (`untrusted_block_fits_after_the_final_redaction`),
  since sizing before redaction cannot cover the expansion after it. The
  pair is one-sided.

The two combined experiments are separate from those counts. Removing
both halves of each pair was detected.

**Verification.** On the build host: `cargo test --workspace`: 901
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. Node: the extension's 6 tests, the panel's 9 and
Discovery's 17 pass. Headed: the delayed-settings check and the Discovery
walk-through, with no page errors and no overflow at 390 px. The real-Pi
tests were not rerun; neither the extension nor `assistant.md` changed.
