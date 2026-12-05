# GPT-6 Astra review P188: quoted escaped unit names in the apt check and checker

- **Review:** GPT-6 Astra, round P188 (2026-11-07), in its own worktree,
  of `git diff 0d5743c..ccd46b5`: a regression fix to accepted Part C
  and Task 25, made by Opus 5.5 through a helper session. systemd 257's
  `systemctl show` quotes escaped unit names in list properties; a
  shared strict helper now unquotes them in the apt unit check, the live
  check and the record-card checker. The reviewer checked the installed
  systemd 257's output read-only and its quoting rules from the
  installed library. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required**, with one finding (P188-C1) and
  non-blocking notes. The unit-name decoding was found exact, with no
  name collision or bypass of the 14.13 list or decision 44's exemption.
  No private operational material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`ccd46b5`.

---

## Part 1 — Review text (P188)

> **CHANGES REQUIRED**
>
> 1. **P188-C1 — Medium: valid `DropInPaths` output is treated as malformed, newly discarding Task 25’s entire service inventory.**
>
>    References: update-desk/crates/ud-root-proto/src/grammar.rs:242; update-desk/crates/ud-root/src/units/show.rs:190; update-desk/crates/ud-adapters/src/checker.rs:1394; update-desk/crates/ud-adapters/src/checker.rs:1649; update-desk/crates/ud-adapters/src/checker.rs:1749.
>
>    The decoder matches systemd’s quoting for valid **unit names**, but not arbitrary filesystem paths. Systemd also emits escaped double quotes, dollar signs and backticks inside double quotes, and preserves ordinary spaces within the quoted word. The helper rejects those escapes; both callers split words before interpreting quotes.
>
>    **Concrete failure:** an unrelated loaded service has `/etc/systemd/system/demo.service.d/50-$local.conf`. Systemd prints `DropInPaths="/etc/systemd/system/demo.service.d/50-\$local.conf"`. `parse_services` now stops at that record, and `list_services` discards the entire scope because the returned count is short. Step 7 becomes unavailable even for an unrelated apt item whose service membership previously worked through package ownership. A filename containing a space produces the same new batch failure.
>
>    The wrapper also refuses these valid forms, although its refusal of such paths predates this change. Extending the unit-name decoder to paths therefore needs more than the current designer’s call.
>
>    **Suggested fix:** tokenize list properties with quote awareness and decode systemd’s actual emitted escapes, then apply unit-name validation or absolute-path validation separately. Preserve rejection of genuinely malformed output and whole-batch failure. Add valid space/escaped-punctuation path fixtures, an acquisition case with an unrelated service, and update the description in update-desk/docs/DESIGN.md:6352 and update-desk/docs/PLAN.md:5315.
>
> Non-blocking notes:
>
> - **Local systemd evidence:** installed systemd is 257.13. A read-only query against a synthetic instance of the stock fsck template showed bare `Id` and double-quoted `Names`/`Requires` with doubled backslashes. Existing escaped names in `list-units --plain --full` were bare; no private names are reproduced here.
> - **Exact quoting rules:** local source was unavailable in the searched locations, so I inspected the installed shared-library disassembly. `shell_maybe_quote` with the list-printer’s zero flags quotes ASCII controls, DEL, invalid UTF-8, space, and `"`, `\`, backtick, `$`, `*`, `?`, `[`, `'`, `(`, `)`, `<`, `>`, `|`, `&`, `;`, `!`. Inside double quotes it escapes `"`, `\`, backtick and `$`; controls use named C escapes or octal escapes. For valid unit names, backslash is the only relevant quoting trigger, so the new decoder covers that domain.
> - **Identity and safety checks:** decoding removes only the display quoting and doubled backslashes; it does not decode literal `\xNN` unit-name escapes. I found no collision between distinct valid systemd names, bypass of the 14.13 list, or widening of decision 44’s exemption. Redundant quoted plain names are accepted, but still undergo the same comparisons.
> - **Coverage:** C1/C2 and D2c’s shared graph queries use the helper. Scalar unit references remain compatible with bare output. The separate `status` alias comparison still splits `Names` without decoding at update-desk/crates/ud-root/src/service.rs:491; PLAN explicitly assigns that pre-existing issue to P187. `list-jobs` returned no jobs, so its escaped-name rendering was not empirically verified.
> - **Batch handling and tests:** parser record `"3"` is wired into acquisition. Short results discard all acquired facts, including earlier batches. The new tests cover escaped-name equality, dependency traversal, template membership and malformed quoting. Additional coverage should put the malformed record after a valid record and assert acquisition discards the prefix.
> - **Separate existing limitation:** update-desk/crates/ud-adapters/src/checker.rs:1220 excludes `-.mount` from acquisition. A dependency closure reaching that stock unit can still leave step 7 unavailable after this fix; the new wrapper fixtures do not demonstrate checker success for that case.
> - DESIGN and PLAN otherwise agree with the implementation. I found no private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding is accepted and fixed. DESIGN 14.4 *As built (Part C1)*'s
*Quoted unit names* note and the D2c sentence are corrected. PLAN Task 27
has a *Review P188* entry after the regression-fix entry.

| Finding | Response | Where |
|---|---|---|
| P188-C1 valid `DropInPaths` output is treated as malformed, discarding Task 25's service inventory | A quote-aware tokenizer (`grammar::show_list`) replaces the split-then-unquote approach. It splits on unquoted spaces and decodes exactly systemd 257's escapes inside one whole quoted word: `\"`, `\\`, `` \` ``, `\$`, the named C escapes and octal. It refuses an unterminated quote, any other escape, an unescaped `$` or backtick inside quotes, a mid-word quote, a raw control character, and invalid UTF-8. Unit-name lists are then checked against the unit-name grammar as before. `DropInPaths` is checked as an absolute path without control characters. A path with a space, `$`, backtick or quote is now valid in the wrapper and the checker. The checker's parser record moves to `systemctl-show` "4". | `ud-root-proto/src/grammar.rs`, `ud-root/src/units/show.rs`, `ud-adapters/src/checker.rs`, tests |
| Note: `status`'s alias comparison splits `Names` without decoding | `status` decodes `Names` with the same tokenizer when `Id` does not match. | `ud-root/src/service.rs`, tests |
| Note: a malformed record after a valid one | The checker returns nothing for a batch with any malformed unit, so the valid prefix is discarded too; a test asserts it. | `ud-adapters/src/checker.rs`, tests |
| Note: the checker never acquires `-.mount` | Recorded as a limitation, and fixed separately (below). | `docs/PLAN.md` |
| Other notes (systemd's exact quoting; no identity collision; coverage; `list-jobs` unverified) | No change. | — |

### Notes

- **Evidence for the quoting.** The helper called `shell_maybe_quote` in the installed `libsystemd-shared-257.so` directly, with the list printer's zero flags. It also ran read-only `systemctl show -p Names` on a non-existent escaped unit. This confirmed the reviewer's list of triggers and escapes. In particular, invalid bytes and noncharacters become octal, and empty elements print as nothing.
- **Designer's calls:**
  - **A path with a control character refuses.** systemd escapes it, but such a path cannot be shown faithfully on a card or in a refusal, and packages and generators do not write one.
  - **The wrapper now accepts drop-in paths with a space, `$`, backtick or quote.** That refusal predates `ccd46b5`. The wrapper opens a drop-in only for a passively exempt unit, through its existing size-capped reader, and judges it like any other drop-in. A refusal naming such a path carries no path detail.
  - **The checker keeps whole-batch failure.** Leaving out one service would quietly count it as not belonging to the item. A valid path can no longer trigger the failure.
  - **Bare words are kept as they were.** A word without quotes is accepted even if it contains a backslash, `$` or `'`, as older systemd prints them; `ccd46b5`'s tests rely on the bare spelling `a\x2db.service`. systemd 257 never prints a backslash bare, so nothing is ambiguous.
- **Tests:** a tokenizer test in proto; wrapper tests for list decoding and for `status`'s names; checker unit tests for drop-in paths and for a malformed record after a valid one; an acquisition test where an unrelated service's quoted drop-in path no longer costs the apt item its step 7; and a root-ns test of quoted drop-in paths in the passive exemption and in the plan and live checks.
- **`-.mount`.** The checker skips names starting with `-`, so step 7 is monitor only whenever a dependency chain reaches the root mount, which a stock start-up chain does. Fixing it touches the same name check as the service inventory, so it is a separate change with its own review.

### Verification

The helper ran fmt, both clippy runs, the release build with its hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1870 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 302 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
