# GPT-6 Astra review P193: the follow-up to P190 and P191

- **Review:** GPT-6 Astra, round P193 (2026-11-07), in its own worktree,
  of `git diff 160805a..7172aab`: the follow-up that P190's and P191's
  responses promised, made by Opus 5.5 through a helper session.
  Quoting documentation is qualified, the root-slice packaging claim is
  conditional, checker acquisition tracks refused dependency names, and
  the unused proto unit-name predicate is removed. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes. The
  change to `complete` was found unable to alter any accepted outcome.
  No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`7172aab`.

---

## Part 1 — Review text (P193)

> **ACCEPTED**
>
> No findings in `git diff 160805a..7172aab`. The P190/P191 follow-up is correctly implemented.
>
> Non-blocking notes:
>
> - **Documentation:** Faithful decoding is distinguished from canonical spelling; C0/DEL/C1 path controls are refused regardless of escaping; wrapper validation, checker dependency filtering, and `status`’s conditional `Names` comparison are accurately distinguished. References: update-desk/docs/DESIGN.md:6384, update-desk/docs/DESIGN.md:6411, update-desk/docs/DESIGN.md:9107, update-desk/crates/ud-root/src/service.rs:535, update-desk/crates/ud-root/src/units/show.rs:121.
>
> - **Root-slice packaging:** The claim is now conditional on package contents, and the test list is explicitly synthetic. This agrees with P191’s recorded evidence. References: update-desk/docs/DESIGN.md:5425, update-desk/docs/PLAN.md:5454, update-desk/crates/ud-adapters/src/checker.rs:2657.
>
> - **P191-C2 and accepted outcomes:** Refused dependencies remain in the acquired facts but are never queried; encountering one sets `complete` false. The only evaluation reader of `UnitFacts.complete` selects between two refusal reasons after a dependency lookup has already failed. Consequently, this change cannot turn an accepted result into a refusal, or vice versa. Other `complete` checks concern different types. References: update-desk/crates/ud-adapters/src/checker.rs:1844, update-desk/crates/ud-adapters/src/checker.rs:1860, update-desk/crates/ud-core/src/checker.rs:3930.
>
> - **Persistence, reliability, and versions:** New acquisitions persist the changed boolean and, where applicable, reason text. Existing stored inputs and results remain unchanged. Reliability validates consistency between the sub-check, step, and verdict; it does not whitelist either reason string, so both remain well-formed, monitor-only results with reliability **No**. Keeping `checker-8` and parser record `systemctl-show` `"4"` is appropriate: evaluation of an identical stored input and list parsing are unchanged. References: update-desk/crates/ud-store/src/card_checks.rs:369, update-desk/crates/ud-store/src/card_checks.rs:398, update-desk/crates/ud-core/src/reliability.rs:138, update-desk/crates/ud-core/src/reliability.rs:232, update-desk/crates/ud-core/src/checker.rs:43, update-desk/crates/ud-adapters/src/checker.rs:79.
>
> - **Removal, records, and regression coverage:** Repository source references leave no caller of the removed proto predicate. The separate adapter predicate remains. The updated acquisition test checks the flag, retained dependency, missing fact, reason, and absence of a query. P191’s Part 2 row correctly records explicit tracking. No regression or private operational material was found in the diff. References: update-desk/crates/ud-adapters/src/checker.rs:1234, update-desk/crates/ud-adapters/tests/checker_acquire.rs:483, update-desk/docs/reviews/astra-p191.md:59.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written; its notes need no change.

### Notes

- The follow-up to P190 and P191 is closed.
- This change touches documentation only, so the follow-up's verification stands: 1875 passed, 0 failed, 13 ignored; all 304 root-ns tests passed.
