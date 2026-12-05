# GPT-6 Astra review P133: Task 25 fixes, the card checker

- **Review:** GPT-6 Astra, round P133 (2026-11-01), in its own worktree,
  of `git diff 046ceb3..92be0db`: the fixes for review P132 to PLAN M8
  Task 25 (DESIGN 14.2 with 14.13). Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with five findings (P133-C1 to C5).
  P132-C2, C4 and C7 were judged resolved. No private operational material
  was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`92be0db`.

---

## Part 1 — Review text (P133)

> **CHANGES REQUIRED**
>
> Reviewed `046ceb3..92be0db`.
>
> | P132 finding | Status |
> |---|---|
> | C1 — Installation-bound readers | Partially resolved: binding improved, but the pip fix introduces an execution-boundary problem. |
> | C2 — Special systemd dependencies | Resolved, including aliases with all actions `none`. |
> | C3 — Service discovery | Partially resolved; indirect launches and other managers remain gaps. |
> | C4 — Cross-account fallback | Resolved independently of health configuration. |
> | C5 — Concurrent runs | Ordinary concurrent claims fixed; stale claims remain finishable. |
> | C6 — Displayed verdict | Wrong-card and unsaved-edit cases fixed; execution-context binding remains missing. |
> | C7 — `dpkg-repack` availability | Resolved: current executable/path facts required; failed acquisition stays unknown. |
>
> 1. **P133-C1 — High: the card now selects an executable outside the established reader contract.**\
>    `update-desk/crates/ud-core/src/checker.rs:1204`, `update-desk/crates/ud-adapters/src/checker.rs:824`
>
>    `update.venv` determines the executable `<venv>/bin/python3`. Ownership and mode checks do not establish that this is Python or a reviewed reader. A script with that name passes those checks and runs before its output is validated. The enrolled-root check for the installation occurs only in step 7, after execution.
>
>    **This is not an acceptable boundary as implemented.** DESIGN 14.2 step 2 admits built-in readers under their existing contracts; the existing Python contract uses normal Python with a fixed reader. The same-account non-goal and decision 14 permit that account’s Python startup hooks; they do not grant the model an arbitrary executable selector. `-I` neither authenticates the executable nor suppresses all venv startup code, including `.pth` execution.
>
>    **Fix:** use an installation-bound `file_version` reader, or establish an independently trusted interpreter context that the card cannot choose. Enforce any installation-root restriction before execution. Add refusal tests for a script masquerading as `bin/python3` and an unenrolled venv.
>
> 2. **P133-C2 — High: unresolved service launches are classified as unrelated.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1336`, `update-desk/crates/ud-core/src/checker.rs:2193`
>
>    Membership uses literal executable/absolute-argument prefixes. For example, `/usr/bin/env demo-cli` with a service-specific `PATH`, or `/bin/sh -c 'exec ./server'` with `WorkingDirectory` inside the installation, produces no matching path. An external wrapper or symlink into a pip/self-update installation also escapes the limited link search. These cases return `Some(false)`, allowing version-only health and excluding the service from reboot traversal.
>
>    **Fix:** distinguish “proven unrelated” from “launch unresolved.” Resolve supported executable, argument, working-directory and symlink forms deterministically; keep ambiguous wrappers/shell launches monitor only. Add acquisition-level fixtures for these cases, including relative launch forms, rather than only supplying preconstructed `exec_paths`.
>
> 3. **P133-C3 — High: installation ownership does not identify every manager running its services.**\
>    `update-desk/crates/ud-adapters/src/checker.rs:1615`
>
>    A user-owned installation causes discovery to scan only that user’s manager. A system unit with `User=demo` and an absolute executable inside demo’s installation is therefore invisible—even with an empty, successfully queried user manager. Conversely, a root-owned global npm installation can be used by user units that the system-manager scan never sees.
>
>    Consequently, “complete” currently means complete for one selected manager, not complete service membership for the item.
>
>    **Fix:** acquire and retain manager/account-qualified membership across relevant system and user managers. Where the required scope cannot be inspected, return monitor only. Test a system unit using a user-owned installation and a user unit using a global installation.
>
> 4. **P133-C4 — Medium: expiry releases admission without invalidating the old claim.**\
>    `update-desk/crates/ud-store/src/card_checks.rs:226`
>
>    Claims older than 30 minutes neither block admission nor consume the failure budget, but `finish_card_check` still accepts them. At the store layer, four claims spaced beyond the window can coexist while completed failures remain zero. Finishing three as failures creates *Not tracked*; finishing the fourth successfully can then save the card while leaving that mark intact.
>
>    **Reachability qualification:** the current public discovery route creates 15-minute sessions and checks expiry before claiming. Thus, I did not establish a normal public-tool exploit of the 30-minute path. The new store contract nevertheless permits the overrun and contradictory result.
>
>    **Fix:** durably expire/supersede abandoned claims and reject their late completion, while retaining a bounded admission budget. Test four expired claims and a late success after three failures. The present overlap test does neither.
>
> 5. **P133-C5 — Medium: the new answer lookup binds card content but not execution context.**\
>    `update-desk/crates/ud-store/src/card_checks.rs:447`
>
>    The same record text retains its hash when its host’s destination, login account, host key or enrolment changes. `card_answer` can therefore return the earlier “Can be updated reliably: yes” result for the new context. P132-C6 explicitly requested context binding as well as content binding.
>
>    **Fix:** bind answer eligibility to the current enrolment revision and relevant host execution context. Show an unchecked/stale state when they differ. Add a test that changes host context while leaving the record unchanged.
>
> Non-blocking notes:
>
> - Migration **0030 looks structurally correct on inspection**: it preserves the previous update guards, makes the hash immutable with null-safe comparison, and leaves legacy hashes `NULL`, conservatively excluding them from current-card answers. Add a populated-0029 upgrade test and direct hash-immutability assertions.
> - The HTTP deadline and hostname-mismatch tests are useful. The helper test demonstrates unknown-operation refusal, rather than running an actual older helper.
> - The bound-Python test uses shell scripts named `python3`; it verifies argv routing, not genuine venv isolation or interpreter trust. Service tests likewise need realistic parser/acquisition cases.
> - The Task 32 template-unit confirmation is appropriately recorded as pending. Checker version is bumped to `checker-2`.
> - I found no private operational material in the reviewed additions.
>
> This review was **read-only, with no network requests**. I created, edited or committed no files and ran no Rust compilation or tests. The reported build-host results were not independently reproduced.

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. `CHECKER_VERSION` is now `checker-3`. Migration
0031 adds the stored card, the abandonment time and the enrolment revision
to each run.

| Finding | Response | Where |
|---|---|---|
| P133-C1 Venv interpreter | The venv's interpreter is no longer run. The bound `python3` path is removed and a new built-in reader, `pip_metadata { venv, package }`, runs nothing: through the read contract it lists `<venv>/lib/python3*/site-packages`, requires exactly one `<name>-<version>.dist-info` whose name matches the package (PEP 503 normalisation, wheel `_` spelling allowed) and takes the `Version:` header of its `METADATA`. None found gives `dist_info_not_found`, several give `dist_info_ambiguous`; both are unknown. Step 2 refuses a venv outside the enrolled roots before anything is read, and step 4 refuses `pip_version` on a pip item. Tests: two venvs at different versions, ambiguous and missing dist-info, a masquerading `bin/python3` never run, an unenrolled venv with nothing read. | `ud-core/src/machine.rs`, `ud-core/src/checker.rs`, `ud-adapters/src/checker.rs` |
| P133-C2 Unresolved launches | Membership is tri-state: member, unrelated or unresolved. A unit is a member when its `WorkingDirectory`, its program, the command after `env`'s options and assignments (looked up through the unit's `PATH` or systemd's default), the words of a `sh -c` script, or another program's absolute and relative path arguments lie in the installation, directly or through symlinks resolved from read-contract facts. A script with an expansion, `eval` or `cd`, or a path whose facts were not read, is unresolved. Policy (Opus 5.5's decision, open to review): an unresolved unit counts as unrelated only when another package's unit file defines it and nothing in it mentions the installation's paths; otherwise the card is monitor only (`service_unresolved`), naming the units. Membership reads are capped at 8,000 paths; beyond that the services are not fully inspected and the card is monitor only. Acquisition-level test from real `systemctl show` text against a real tree: `env`, `sh -c`, an interpreter script, `WorkingDirectory`, a wrapper symlink and an unrelated control. | `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs` |
| P133-C3 Every manager | The system manager (including units with `User=`) is always listed, with the user managers of the transport account and of every enrolled account; members are kept per manager and account. A required manager that cannot be inspected makes the card monitor only. Until per-user logins exist (Task 27), another account's user manager cannot be inspected, so on a host with a second enrolled account every card is monitor only. Only system-manager members join the reboot check; a user-level item's health unit is read from that account's manager. DESIGN 14.2 step 7 gains an honest-limit sentence: services of non-enrolled accounts' user managers are outside the desk's view. Tests: a system unit with `User=demo` on demo's installation, a user unit on a root-owned global npm install, an uninspectable and a missing manager. | `ud-adapters/src/checker.rs`, `ud-core/src/checker.rs`, DESIGN 14.2 |
| P133-C4 Stale claims | When an item's next run is claimed, its runs claimed more than 30 minutes earlier are durably marked abandoned; `finish_card_check` refuses them, the 0031 trigger makes an abandoned run immutable, and abandoned runs count toward the three attempts. When an abandoned run is the third attempt, the item becomes *Not tracked* and keeps that run's stored card as the draft. Tests: four claims spaced beyond the window, and a late success after three failures refused. | migration 0031, `ud-store/src/card_checks.rs` |
| P133-C5 Context binding | Each run stores the host's enrolment revision (destination, accounts, host key and capability). `card_answer` returns a result only when that revision is the host's current one; otherwise the row reads "Not checked for the current host settings." Test: the host's settings change while the record stays unchanged. | migration 0031, `ud-store/src/card_checks.rs`, `ud-web/src/view.rs` |
| Notes | Added `populated_0029_upgrades_and_hashes_stay_fixed`: an upgrade from a populated 0029 database through 0031, and direct SQL updates of the card hash, card, enrolment revision and abandonment time all rejected. The bound-Python test is gone with the bound interpreter; the service tests now run on real `systemctl show` text. | tests |

### Notes

- The shell-script reading is deliberately conservative and not a full
  shell parser: anything it cannot follow is unresolved, never unrelated.
- The account-home restriction on `pip_metadata` waits for Task 27, which
  stores every account's home in the enrolment record; PLAN Task 27 already
  carries it.
- PLAN Task 25's "As built" note covers these changes.

### Verification

On the build host: fmt clean; `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean; `cargo test --locked --workspace
--no-fail-fast` 1318 passed, 0 failed, 13 ignored (the existing
environment-gated tests). A search of the changed files found no private
host names, addresses, account names, thread ids or local paths.
