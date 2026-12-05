# GPT-6 Astra review P132: Task 25, the card checker

- **Review:** GPT-6 Astra, round P132 (2026-11-01), in its own worktree,
  of `git diff 8c0e3f7..046ceb3`: the implementation of PLAN M8 Task 25
  (DESIGN 14.2 with 14.13). Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **changes required**, with seven findings (P132-C1 to C7).
  The committed TLS fixture key was judged acceptable. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`046ceb3`.

---

## Part 1 — Review text (P132)

> **CHANGES REQUIRED**
>
> Reviewed `8c0e3f7..046ceb3`. The checker is deterministic, but several paths can accept insufficient or incorrectly associated evidence.
>
> 1. **P132-C1 — High: installed readers are not bound to the update’s installation.**\
>    `update-desk/crates/ud-core/src/checker.rs:1234`\
>    Step 4 accepts `npm_global_version` and `pip_version` based only on package name. Those readers run the transport account’s default `npm`/`python3`; neither selects `update.prefix` or `update.venv`. A card can therefore read a system Python package while claiming to update a different virtual environment, and pass. Bind the reader to the exact installation, or require an appropriate file reader until that is supported. Test two installations of the same package with different versions.
>
> 2. **P132-C2 — High: special systemd units are not categorically refused as dependencies.**\
>    `update-desk/crates/ud-core/src/checker.rs:1952`\
>    Dependency traversal checks only four target names and non-`none` actions. It does not reject `u.special()`. Consequently, another special unit—or its alias—with all four actions set to `none` can pass, contrary to DESIGN 14.13’s explicit dependency prohibition. After applying the permitted passive-subject exemption, reject all special names and aliases during traversal. The existing test sets `SuccessAction=reboot-force`, so it does not expose this gap.
>
> 3. **P132-C3 — High: omitting `health.unit` bypasses service discovery for non-apt items.**\
>    `update-desk/crates/ud-core/src/checker.rs:1997`\
>    `service_health` immediately passes non-apt items without a health unit. Their reboot-subject set is also empty. An npm, pip or self-update item running a service can therefore receive full acceptance with version-only health simply because Pi omitted the unit. Apt service detection additionally excludes every name containing `@`, missing running instances. Acquire deterministic service-membership facts, including instances, and keep cards monitor only when the required facts are unavailable.
>
> 4. **P132-C4 — Medium: the stated account-mismatch fallback is not enforced generally.**\
>    `update-desk/crates/ud-core/src/checker.rs:1711`\
>    An enrolled install-root owner is accepted without comparing it with `transport_account`. That comparison occurs only in health-unit/socket checks. With empty health, a card read as account A can pass for an installation owned by account B. Enforce the documented monitor-only fallback independently of health configuration, and acquire account-dependent readers through the item’s account when supported. Add a cross-account, version-only test.
>
> 5. **P132-C5 — Medium: concurrent finishes can prematurely mark an item Not tracked and lose subsequent results.**\
>    `update-desk/crates/ud-store/src/card_checks.rs:319`\
>    `attempts` counts claims, including running checks. If three runs are claimed, the first failure creates the immutable Not tracked row. Another failure then hits its primary-key constraint, rolling back that run’s completion; a later success leaves a contradictory Not tracked mark. Keep claim counting for admission, but determine exhaustion from completed failures, or serialize acquisition per session/item. Test overlapping claims finished in different orders, including a success.
>
> 6. **P132-C6 — Medium: Monitoring can display a result for a different, unsaved card.**\
>    `update-desk/crates/ud-store/src/card_checks.rs:376`\
>    `latest_card_check` selects solely by record ID. Failed owner edits are retained without saving the card; successful edits whose save loses a revision race are also recorded. Either can become the displayed verdict for the unchanged catalog card—including “Can be updated reliably: yes.” Associate results with the checked card’s content hash and execution context, and select results matching the current card. Test rejected edits and stale-save races.
>
> 7. **P132-C7 — Medium: rebuild availability can pass without a usable `dpkg-repack`.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1312`, `update-desk/crates/ud-core/src/checker.rs:2238`\
>    Acquisition treats any regular file named `dpkg-repack` as available, without checking executability. If acquisition fails, evaluation falls back to the older enrolment capability. Both can report restore material available when no runnable rebuild tool has been established. Validate the executable on the intended fixed path, and treat unavailable current facts as unknown. Test a non-executable file and failed acquisition after an earlier positive capability.
>
> Non-blocking review notes:
>
> - HTTPS address filtering, connection pinning, per-hop checks, credential-origin restriction, TLS verification and body caps look sound on inspection. Add deadline and hostname-mismatch tests. I found no card-field shell/SSH injection in the inspected execution paths.
> - The optional read metadata and new extraction operations fail closed with older helpers. An explicit compatibility test would strengthen coverage.
> - The flag defaults off, and version-1 suggestions retain owner acceptance. Migration 0029 preserves the 0028 catalog guards; successful catalog writes and check completion share a transaction. Repeated finishing is rejected, rather than returning an idempotent result.
> - Deferring wrapper-only facts, saved-deb acquisition, account-home checks and observations is reasonable within the recorded task boundaries, provided missing prerequisites remain non-actionable. The conservative drop-in rule is sound.
> - The committed private key is a **synthetic leaf key**, not a CA private key. The certificates name reserved `.example` hosts and production uses Mozilla roots. Keeping this fixture is acceptable; generation at test time is optional. I found no private operational material in the reviewed additions.
>
> This review was **read-only, with no network requests**. I created or edited no files and ran no Rust compilation or tests. The reported build-host test results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. `CHECKER_VERSION` is now `checker-2`.

| Finding | Response | Where |
|---|---|---|
| P132-C1 Reader binding | npm: `npm_global_version` on an `npm` item is refused at step 4; the card must read `<prefix>/lib/node_modules/<pkg>/package.json` with `file_version`. pip: `pip_version` on a `pip` item runs the venv's own `bin/python3 -I` with the fixed reader script; step 2 requires that interpreter and its ancestors owned by root or the transport account and not group/other-writable, and step 5 refuses a reading from any other program (`installed_unbound`). A venv owned by another account is refused at step 2, since running its interpreter would run that account's code. Test with two installations of each at different versions. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs` |
| P132-C2 Special units | The 15 special units and anything aliased to one are unsafe anywhere in the reboot traversal, even with every action `none`; the only exception remains an exempt unit the item's own packages ship (passive subject). | `ud-core/src/checker.rs` |
| P132-C3 Service discovery | Member services are found deterministically: any unit the item's manager lists (loaded, running or not, template instances, enabled unit files) defined by the item's apt packages or with an `ExecStart` program or absolute argument inside the npm package directory, venv, install root or keg. A running or enabled member on a card without `health.unit` makes it monitor only (`service_needs_health`), with the reason returned to Pi; members join the reboot check; missing or incomplete facts mean monitor only. | `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs` |
| P132-C4 Account mismatch | A separate step-7 check makes any item whose account differs from the transport account monitor only, whatever its health. | `ud-core/src/checker.rs` |
| P132-C5 Concurrent runs | One running run per item per discovery session; a second claim gets "A check of this item is already running". Exhaustion counts completed failures only; a success after failures keeps the item tracked; a run that never finishes stops blocking after 30 minutes and never counts as a failure. | `ud-store/src/card_checks.rs` |
| P132-C6 Shown verdict | Migration 0030 stores each run's canonical card SHA-256; Monitoring shows only the newest run for the record's current card that produced a catalog revision or is a scheduled re-check. Tests for a rejected edit and a lost-save race. | migration 0030, `ud-store`, `ud-web/src/view.rs` |
| P132-C7 Rebuild tool | `dpkg-repack` counts only as an executable regular file on the fixed path with root-owned, non-writable ancestors, read in this check; a failed read is unknown, never the enrolment record's earlier answer. | `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs` |
| Notes | Added `CheckerHttp` deadline and hostname-mismatch tests, and a read-helper test that an unknown extraction kind is refused for the whole request (how an older helper reacts). The fixture key is kept. | tests |

### Notes

- One assumption needs a real host: `systemctl show` on an uninstantiated
  template unit (`foo@.service`) succeeds. If not, such items stay monitor
  only. PLAN Task 32 step 9 now confirms it on the VM.
- PLAN Task 25's **Commit** line is ticked, and its "As built" note covers
  these changes.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1308 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
