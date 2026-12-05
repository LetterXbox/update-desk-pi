# GPT-6 Astra review P203: the follow-up to P200

- **Review:** GPT-6 Astra, round P203 (2026-11-07), in its own worktree,
  of `git diff da055b7..33ae495`: the follow-up that P200's response
  promised, made by Opus 5.5 through a helper session. Record-id
  wording is corrected; Re-check's two 409 answers carry a reason code
  and the page shows an outside-scope refusal on the row; web tests are
  added for field order, malformed selections, the outside-scope
  refusal and a real running check. Code read only; the reviewer did
  not compile or run the tests.
- **Verdict:** **accepted**, with one low-severity note (P203-C1) on test
  robustness. No other client of the changed route was found. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `33ae495`.

---

## Part 1 — Review text (P203)

> **ACCEPTED**
>
> Reviewed `da055b7..33ae495` against P200 Part 2. No blocking findings. Task 28 Part A was excluded.
>
> 1. **P203-C1 — Low: the gate still has a wall-clock race under heavy load.**\
>    References: update-desk/crates/ud-web/tests/update_click.rs:1400; update-desk/crates/ud-web/tests/update_click.rs:1478; update-desk/crates/ud-web/tests/common/mod.rs:353; update-desk/crates/ud-adapters/src/transport/process.rs:92.\
>    The marker synchronizes entry correctly, but the held command retains its five-second probe timeout. If the runner stalls after `started` appears, the command can time out before the competing requests or release, causing an unexpected response or failed final `accepted` assertion. `Gate::held` allows approximately ten seconds, exceeding that command deadline. Suggested fix: give this fixture a larger explicit probe timeout than its synchronization budget, or exclude gate waiting from the command timeout while retaining an overall test deadline. This is non-blocking test robustness.
>
> Non-blocking notes:
>
> - **P200-C1 is correct.** The documentation now distinguishes encoding tolerance from valid catalog IDs, and the fixture explicitly checks that its synthetic 128-character ID is invalid. References: update-desk/docs/DESIGN.md:5487; update-desk/crates/ud-web/tests/update_click.rs:959.
> - **P200-C2 is correct.** Both 409 responses carry `error` and `reason`. Only `check_running` starts waiting; another 409 displays text on the row and returns before re-enabling its button. References: update-desk/crates/ud-web/src/routes/inventory.rs:155; update-desk/crates/ud-web/static/app.js:45; update-desk/crates/ud-web/templates/inventory.html:41.
> - **No other repository client breaks.** The changed page handler is the only production caller of this route. Pi’s `ud_recheck_request` invokes its separate built-in probe implementation; the Run check now handler uses a different, unchanged route. References: update-desk/crates/ud-assistant/src/tools.rs:732; update-desk/crates/ud-web/static/app.js:20.
> - **P200-C3 adds the promised coverage:** browser field order and replay, 17 rejection cases with no click writes, outside-scope refusal, and actual running-check overlap in both directions. The UI assertions inspect source strings rather than execute browser behavior. References: update-desk/crates/ud-web/tests/update_click.rs:1166; update-desk/crates/ud-web/tests/update_click.rs:1202; update-desk/crates/ud-web/tests/update_click.rs:1326; update-desk/crates/ud-web/tests/update_click.rs:1428.
> - `/bin/sleep` deliberately bypasses the fixture-only `PATH`; file markers, not the sleep duration, establish ordering. It assumes an executable supporting fractional sleeps at that path. Linux alone does not guarantee this: failure is suppressed and becomes busy polling. Documenting or checking that prerequisite would improve diagnostics. Reference: update-desk/crates/ud-web/tests/update_click.rs:57.
> - No product regression or private operational material was identified in the scoped diff.
>
> This review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written.

| Note | Response | Where |
|---|---|---|
| P203-C1 the gate test has a wall-clock race under heavy load | Taken up in a later follow-up: give the held command a probe timeout larger than the gate's synchronization budget, and check the `/bin/sleep` prerequisite with a clear diagnostic. | `ud-web/tests/update_click.rs` |

### Notes

- The follow-up to P200 is closed.
- This change touches documentation only, so the follow-up's verification stands: 1991 passed, 0 failed, 13 ignored; all 310 root-ns tests passed.
