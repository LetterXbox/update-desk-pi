# GPT-6 Astra review P190: decoding systemd's list quoting, fixes for review P188

- **Review:** GPT-6 Astra, round P190 (2026-11-07), in its own worktree,
  of `git diff 76d8431..2e2fd94`: the answer to P188, made by Opus 5.5
  through a helper session. A quote-aware tokenizer decodes systemd
  257's escapes inside quoted list words; unit names and drop-in paths
  are validated separately; the wrapper accepts drop-in paths with a
  space, `$`, backtick or quote; `status` decodes `Names`. The reviewer
  checked the installed `libsystemd-shared-257.so`'s quoting routines.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P188-C1 was found closed. This closes the quoted-names regression fix.
  No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`2e2fd94`.

---

## Part 1 — Review text (P190)

> **ACCEPTED**
>
> No blocking findings in `76d8431..2e2fd94`. P188-C1 is addressed: quoted drop-in paths remain intact, decode correctly, and no longer discard Task 25’s service inventory merely because they contain spaces or escaped punctuation.
>
> Non-blocking notes:
>
> - **Installed-library evidence.** I inspected `libsystemd-shared-257.so`’s disassembly, including the list printer’s zero-flags call to `shell_maybe_quote`, its escaping routine, `cescape_char`, and Unicode validation. Inside quotes, the decoder correctly handles `\"`, `\\`, `` \` ``, `\$`, and `\a`, `\b`, `\f`, `\n`, `\r`, `\t`, `\v`. It correctly rejects `\'`, `\e`, hexadecimal/Unicode escapes, incomplete escapes, unescaped dollar signs/backticks, raw ASCII controls, and broken whole-word quoting. References: update-desk/crates/ud-root-proto/src/grammar.rs:253; update-desk/crates/ud-root-proto/src/grammar.rs:279.
>
> - **Octal and Unicode.** Three octal digits with a first digit of `0`–`3` produce exactly one byte without overflow. Short escapes, non-octal digits and `\400` refuse. Final UTF-8 validation rejects invalid byte sequences without replacement-character collisions. Systemd escapes Unicode noncharacters bytewise; Rust accepts their valid UTF-8 encodings, so these decode faithfully. Truly invalid UTF-8 that the quoting routine can represent is deliberately refused. Decoded C0, DEL and C1 controls are subsequently refused as paths. C1 characters can actually be printed literally by systemd, so the documentation’s statement that systemd escapes every refused control character is too broad. References: update-desk/crates/ud-root-proto/src/grammar.rs:288; update-desk/crates/ud-root-proto/src/grammar.rs:312; update-desk/crates/ud-root-proto/src/grammar.rs:316.
>
> - **“Exact” needs a qualification.** This is faithful decoding within the supported domain, not validation that an input is systemd 257’s canonical spelling. For example, `"/etc/\141.conf"` is accepted as `/etc/a.conf`, although systemd prints the latter bare. Redundant quotes, raw noncharacters and legacy bare punctuation are also accepted. These additional spellings do not establish a safety bypass: comparisons and reads use the decoded value. Clarifying this would make DESIGN’s wording and the checker’s “output systemd does not print is no evidence” comment more precise. References: update-desk/docs/DESIGN.md:6333; update-desk/crates/ud-adapters/src/checker.rs:1402.
>
> - **Empty elements and identity.** With zero flags, systemd prints an empty element as nothing; its list format therefore cannot preserve arbitrary empty elements. The tokenizer ignores separator-only input and accepts explicit `""` as an empty string, which the wrapper’s unit/path validators reject. Neither valid unit names nor absolute drop-in paths can be empty. I found no collision between distinct supported, nonempty values printed by systemd 257. Literal unit-name `\xNN` sequences remain literal. Bare backslashes, `$` and `'` are acceptable compatibility inputs: the bare branch never interprets escapes, and quotes cannot occur mid-word. References: update-desk/crates/ud-root-proto/src/grammar.rs:257; update-desk/crates/ud-root/src/units/show.rs:121.
>
> - **Wrapper safety.** Decoded paths go directly to filesystem APIs, without shell expansion or another tokenization pass. The passive exemption still requires the root unit’s qualifying vendor fragment; its drop-ins remain subject to strict assessment. Decision 44’s dependency-link paths are constructed separately and retain their exact link, canonical-target, ownership and payload checks. Spaces, quotes and `$` do not weaken those checks. Refusal details filter these characters rather than interpolate them into messages. References: update-desk/crates/ud-root/src/units/show.rs:547; update-desk/crates/ud-root/src/units/check.rs:173; update-desk/crates/ud-root/src/units/check.rs:287; update-desk/crates/ud-root/src/units/layout.rs:251; update-desk/crates/ud-root/src/step.rs:133.
>
> - **Regression coverage and batch behavior.** C1/C2a/C2b and D2c’s shared queries retain decoded-name comparisons and wrapper name validation. Checker acquisition propagates a malformed batch as `None`, discarding earlier accumulated results; parser record `"4"` is installed. The added tests cover the original inventory regression, malformed records after valid ones, decoded filenames actually opened by the passive exemption, strict rejection of unsafe drop-in content, and plan/live checks. I inspected these tests without running them. References: update-desk/crates/ud-adapters/src/checker.rs:1754; update-desk/crates/ud-adapters/src/checker.rs:1805; update-desk/crates/ud-adapters/tests/checker_acquire.rs:317; update-desk/crates/ud-root/tests/root_ns.rs:3569.
>
> - **Status and documentation.** The `status` alias fix correctly decodes `Names` when `Id` differs. When `Id` matches, `Names` remains unevaluated; DESIGN’s blanket statement that malformed `Names` refuses should be qualified accordingly. Also, full unit-name validation occurs in the wrapper’s `unit_list`; checker list parsing and the status helper do not independently validate every decoded name. These are documentation qualifications, not demonstrated regressions. DESIGN/PLAN otherwise agree with the implementation and designer’s calls. I found no private operational material in the diff. References: update-desk/crates/ud-root/src/service.rs:535; update-desk/crates/ud-root/src/service.rs:565; update-desk/crates/ud-adapters/src/checker.rs:1421; update-desk/docs/DESIGN.md:9063.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. Its notes ask for documentation
qualifications only; they are made in a follow-up change.

| Note | Response | Where |
|---|---|---|
| C1 controls can be printed literally, so "systemd escapes every refused control character" is too broad | Wording to be qualified in the follow-up. | `docs/DESIGN.md` |
| "Exact" means faithful decoding within the supported domain, not canonical-spelling validation | Wording to be qualified in DESIGN and in the checker's comment in the follow-up. Comparisons and reads use the decoded value, so the extra spellings are no bypass. | `docs/DESIGN.md`, `ud-adapters/src/checker.rs` |
| `status` leaves `Names` unevaluated when `Id` matches; full name validation is the wrapper's `unit_list` | Wording to be qualified in the follow-up. | `docs/DESIGN.md` |
| Octal, Unicode, empty elements, identity, wrapper safety, batch behaviour, regressions | No change. | — |

### Notes

- The quoted-names regression fix (`ccd46b5`, answered in `2e2fd94`) is closed.
- This change touches documentation only, so the P188 verification stands: 1870 passed, 0 failed, 13 ignored; all 302 root-ns tests passed.
