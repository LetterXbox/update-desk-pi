# GPT-6 Astra review P184: owner decision 44, fixes for review P182

- **Review:** GPT-6 Astra, round P184 (2026-11-06), in its own worktree,
  of `git diff ba21c03..e746c77`: the fixes for review P182 of owner
  decision 44 (systemd 257's special-boot targets join the 14.13 list).
  Both ends of a diversion are kept and excluded from the exemption; a
  statoverride of the link or its supporting files refuses; a real
  dependency directory is required and the link must resolve to the
  hashed vendor file. Under the owner's exception of 2026-11-06 the
  fixes were written by a separate GPT-6 Astra session; the reviewer was
  told so. Part D2c's `service` effect closure, under separate review,
  was out of scope. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  P182-C1 to C3 were found closed. This closes owner decision 44's
  implementation. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`e746c77`.

---

## Part 1 — Review text (P184)

> **ACCEPTED**
>
> No P184-C findings. By inspection, P182-C1, C2 and C3 are closed within the requested scope.
>
> - **P182-C1 — closed.** Ownership parsing preserves both diversion ends and associates annotations with the preceding pathname. The shared proof also reads the diversion database, covering candidate paths absent from installed lists. Both sources are canonicalised before exclusion. The database reader enforces the 64 MiB cap, complete three-line records, final newline, pathname/package checks and regular-file access. Its record layout and local-diversion `:` marker agree with the installed dpkg binary; annotation forms agree with dpkg-query(1). References: update-desk/crates/ud-root/src/units/dpkg.rs:125, update-desk/crates/ud-root/src/units/dpkg.rs:151, update-desk/crates/ud-root/src/units/check.rs:252.
>
> - **P182-C2 — closed.** Installed, candidate and live link attribution check statoverrides against all three complete paths: link, parent unit and target unit. Matching handles merged-`/usr` spellings, repeated slashes, dots, trailing slashes and NUL termination; dot-dot conservatively removes the exemption. Prefix matches cannot substitute for complete paths. References: update-desk/crates/ud-root/src/units/check.rs:272, update-desk/crates/ud-root/src/units/check.rs:925, update-desk/crates/ud-root/src/units/layout.rs:447.
>
> - **P182-C3 — closed.** Installed-link attribution requires a real dependency directory and canonical resolution to the exact vendor target subsequently opened as a regular file and hashed. Live verification invokes that helper. Search-directory parents are separately walked by `Layout::load()`, including in live verification, so persistent parent symlinks cannot bypass the directory check. References: update-desk/crates/ud-root/src/units/check.rs:287, update-desk/crates/ud-root/src/units/check.rs:343, update-desk/crates/ud-root/src/units/layout.rs:107, update-desk/crates/ud-root/src/units/show.rs:392.
>
> The exemption remains restricted to the three exact parent names, vendor directories, `.wants`/`.requires`, listed special-unit basenames and exact `../<basename>` link text. `/run`, `/etc`, foreign candidate entries, alias or instance spellings, and merely normalisation-equivalent link text cannot acquire it. Candidate supporting files must belong to the same systemd archive. References: update-desk/crates/ud-root/src/units/layout.rs:251, update-desk/crates/ud-root/src/units/check.rs:913.
>
> Non-blocking notes:
>
> - I found no regression to Parts C1, C2a or D1. Existing inventory/list parsing and the merged-directory statoverride matcher retain their previous behaviour; the new ownership parser and full-path matcher are separate.
> - The seven namespace tests and two unit tests cover the reported failures, including isolated candidate attribution and differing installed/candidate payloads. Additional diversion-reader cases for the local `:` marker, non-UTF-8 input and the size boundary would strengthen coverage. References: update-desk/crates/ud-root/tests/root_ns.rs:12633, update-desk/crates/ud-root/tests/root_ns.rs:12770.
> - DESIGN and PLAN agree with the implementation. Historical symlink provenance, concurrent-root races and real dpkg/VM validation remain explicitly documented limits. Reported test results were not independently rerun. References: update-desk/docs/DESIGN.md:6389, update-desk/docs/DESIGN.md:6431, update-desk/docs/PLAN.md:3294.
> - No newly introduced private operational material was found. The excluded owner decisions, accepted designs and separate D2c service-effect review were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. Its notes need no change now.

| Note | Response | Where |
|---|---|---|
| No regression to Parts C1, C2a or D1 | No change. | — |
| More diversion-reader cases (the local `:` marker, non-UTF-8 input, the size boundary) would strengthen coverage | Deferred; noted for the next change to the diversion reader. | — |
| Historical symlink provenance, concurrent-root races and real dpkg behaviour remain documented limits | No change. They stay VM-stage checks, as DESIGN lists. | — |

### Notes

- Owner decision 44 is built and accepted. A Debian 13 `systemd` update is no longer refused for systemd's own special-boot targets. Task 32's `systemd_package_upgrade_planned_under_bounded_rules` remains the real-package check at the VM stage.
- PLAN gains a P184 note with the next change to PLAN, since another change to PLAN was in progress when this file was added.
- This change touches documentation only, so the P182 verification stands: 1829 passed, 0 failed, 13 ignored; all 267 root-ns tests passed.
