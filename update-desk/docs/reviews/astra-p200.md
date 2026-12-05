# GPT-6 Astra review P200: Task 27b part 2, a selection and one card's Re-check

- **Review:** GPT-6 Astra, round P200 (2026-11-07), in its own worktree,
  of `git diff 521b08c..0129d6a`: PLAN Task 27b part 2, made by Opus 5.5
  through a helper session. Inventory rows offering Update can be ticked
  and submitted as one click of at most 100 items, which the existing
  transaction compares item by item; a row's Re-check re-checks only
  that card through `POST /api/records/{id}/recheck`, behind the CSRF
  guard and `--pi-updates`. Code read only; the reviewer did not compile
  or run the tests.
- **Verdict:** **accepted**, with three low-severity notes (P200-C1 to
  C3), none blocking. The authorization boundary was found preserved,
  and Pi was found to have no route to the Re-check. This closes Task
  27b. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `0129d6a`.

---

## Part 1 — Review text (P200)

> **ACCEPTED**
>
> No blocking findings in `521b08c..0129d6a`. P199’s changes were excluded.
>
> The selection preserves the authorization boundary: ordinary submission includes only checked boxes; selection parsing rejects mixed fields; duplicate records return 422; and the transaction re-evaluates every item before writing. A stale or ineligible item refuses the entire selection. The click id remains bound to the complete ordered request, preserving P195-C1. References: update-desk/crates/ud-web/src/routes/updates.rs:79; update-desk/crates/ud-store/src/clicks.rs:339; update-desk/crates/ud-store/src/clicks.rs:485.
>
> The 100-item limit is enforced in the page, route and store. The encoding is unambiguous, independent of metadata field order, and comfortably fits the normal form’s 64 KiB limit. Version-1 basket controls remain separate.
>
> Re-check requires the owner session, CSRF token and matching Origin. Its 404/409 guards precede checker work; it shares the manual/scheduled check gate and passes only the requested card to the checker. Pi’s tool router exposes no corresponding route, and its existing re-check tool runs built-in probes only. References: update-desk/crates/ud-web/src/routes/inventory.rs:130; update-desk/crates/ud-web/src/scheduled.rs:93; update-desk/crates/ud-web/src/csrf.rs:90; update-desk/crates/ud-assistant/src/tools.rs:732.
>
> Non-blocking notes:
>
> 1. **P200-C1 — Low: documentation overstates permitted record IDs.**\
>    References: update-desk/docs/DESIGN.md:5481; update-desk/crates/ud-core/src/hosts.rs:128; update-desk/crates/ud-web/tests/update_click.rs:947.\
>    DESIGN says record IDs may contain dots, and the size test calls 128-character IDs the longest IDs. Catalog record IDs actually permit lowercase letters, digits and hyphens, up to 63 characters. Someone following the documentation would have a dotted ID rejected. Describe the encoding as tolerant of dots and the 128-character fixture as a conservative synthetic bound; no validator change is needed.
>
> 2. **P200-C2 — Low: outside-scope refusal appears as a running check.**\
>    References: update-desk/crates/ud-web/static/app.js:43; update-desk/crates/ud-web/src/routes/inventory.rs:148.\
>    If another tab removes a record from scope, clicking its stale Re-check button receives 409, but the UI displays “Check running…” and suppresses the refusal reason until reloading. Distinguish busy from outside-scope responses and display the latter. The backend correctly refuses without starting work.
>
> 3. **P200-C3 — Low: several requested edge cases lack direct web coverage.**\
>    References: update-desk/crates/ud-web/tests/update_click.rs:742; update-desk/crates/ud-web/tests/update_click.rs:1042.\
>    The tests synthesize form metadata before checkbox values, whereas browsers submit these external checkboxes first; concurrency coverage manually sets the gate. Add cases for browser field order, duplicate/malformed/mixed selection fields, outside-scope refusal, and overlap with an actual blocked manual or scheduled check. Inspection found the implementation sound, but these regressions could escape the current tests.
>
> The designer’s calls otherwise agree with DESIGN/PLAN. No private operational material was identified in the diff.
>
> This review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. Its three low-severity notes are
taken up in a follow-up change.

| Note | Response | Where |
|---|---|---|
| P200-C1 the documentation overstates permitted record ids | The follow-up will describe the encoding as tolerant of dots, and the 128-character fixture as a conservative synthetic bound. Catalog record ids are lowercase letters, digits and hyphens, up to 63 characters. | `docs/DESIGN.md`, tests |
| P200-C2 an outside-scope refusal appears as a running check | The follow-up will tell a busy answer from an outside-scope one on the page, and show the reason. | `ud-web/static/app.js` |
| P200-C3 several edge cases lack direct web coverage | The follow-up will add web cases for browser field order, duplicate, malformed and mixed selection fields, the outside-scope refusal, and overlap with a real blocked check. | `ud-web/tests/update_click.rs` |

### Notes

- **Task 27b is closed**, after rounds P195, P197, P199 and P200. Task 28, Pi performing an item, comes next.
- This change touches documentation only, so part 2's verification stands: 1957 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
