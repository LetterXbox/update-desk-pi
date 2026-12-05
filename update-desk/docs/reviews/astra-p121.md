# GPT-6 Astra review P121: the owner's answers on the designer's additions

- **Review:** GPT-6 Astra, round P121 (2026-11-01), in its own worktree,
  of `git diff f84d2fd..252fe9d`: the owner's answers of 2026-11-01 to the
  seven designer's additions (section 13 items 40 to 42, DESIGN 14.13, PLAN
  Task 24a and the related Task 25, 27 and 32 changes, REQUIREMENTS).
- **Verdict:** **changes required**, with three findings (P121-C1 to C3).
  Decisions 40 to 42 were preserved; the findings concern their design. No
  private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`252fe9d`.

---

## Part 1 — Review text (P121)

> **CHANGES REQUIRED**
>
> Reviewed `f84d2fd..252fe9d` against P120 and the recorded owner decisions. Decisions 40–42 are preserved; the findings concern their implementation design.
>
> 1. **P121-C1 — High — Shutdown-unit exemption also permits direct activation.**\
>    `update-desk/docs/DESIGN.md:5368`, `update-desk/docs/DESIGN.md:6161`\
>    Step 7 exempts these units as subjects, and the wrapper repeats that same check before `service`. A `systemd` card can name a package-owned shutdown service as its health unit; starting or restarting it then passes the exemption without a reboot approval. Backup and restore can also start the health unit. “Never as dependencies” does not protect direct activation.
>
>    **Fix:** Restrict the exemption to passive package-file assessment. Keep these units ineligible as operational health units and refuse their direct activation through ordinary `service`, backup and restore paths. Add tests covering direct activation and aliases, alongside dependency tests.
>
> 2. **P121-C2 — High — Mandatory Fetch Metadata breaks plain LAN HTTP.**\
>    `update-desk/docs/DESIGN.md:6124`\
>    The new text requires `Sec-Fetch-Site: same-origin` for every change. Browsers generally omit Fetch Metadata headers on non-trustworthy plain HTTP origins, including ordinary LAN addresses. Following this rule would reject Settings and Update actions in the owner’s default deployment. It also contradicts §9.3’s “when the browser sends it.”
>
>    **Fix:** Preserve §9.3 explicitly: require the session token and exact configured Origin; validate Fetch Metadata when present. Keep it mandatory in exact-rewrite proxy mode. Test a valid LAN HTTP mutation without the header, plus foreign-Origin rejection.
>
> 3. **P121-C3 — Medium — The systemd-update promise conflicts with generator refusal.**\
>    `update-desk/docs/DESIGN.md:6160`, `update-desk/docs/PLAN.md:3025`\
>    The exemption is presented as allowing `systemd` updates, and the new test expects a real-package plan to pass. But §14.4 still refuses any package shipping a systemd generator; `systemd` ships generators. Exempting unit files does not resolve that refusal.
>
>    **Fix:** Reconcile the promise and test with the generator policy. Either retain generator refusal and narrow the claimed exemption/test outcome, or design a bounded generator-handling rule with corresponding evidence. Do not silently exempt generator execution.
>
> **Non-blocking implementation-review notes:**
>
> - Task 24a should test atomic password activation against concurrent automatic-session creation, session-realm changes across enable/reset/restart, and preservation of proxy authentication. Clarify Settings behavior in proxy mode.
> - Make `apt-install`’s separate planning, coverage and immediate pre-execution revalidation explicit in Task 27. Additional npm packages inherit coverage of **both directories and bin links** from §14.5.
> - Define saved-package behavior when no safe eviction can satisfy the size cap. Rebuild fixtures must remove every fallback copy and refresh repository metadata.
> - Task 32 still mentions first-run setup; align it with automatic sessions.
>
> No new forward implementation dependency was found. Task 27’s VM tests remain deferred validation in Task 32. No private material was found in the diff, and `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime tests were run.**

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted.

| Finding | Response | Where |
|---|---|---|
| P121-C1 Direct activation | The exemption is now passive only: it applies when the desk assesses package files (the file-by-file check of 14.4, and step 7's reading of the units an item's packages ship). Everywhere else the shutdown and special-boot units count as unsafe: never exempt as dependencies, never a health unit under their own names or aliases (so backup and restore never start one), and refused by the wrapper's `service` verb under any name. New tests: `service_refuses_shutdown_units_and_aliases`, and a health-unit case in Task 25's exemption test. | DESIGN 14.2 step 7, 14.13; PLAN Tasks 25, 27 |
| P121-C2 Fetch Metadata | My 14.13 text was wrong; the code was not. 14.13 now restates 9.3: the session token and the exact configured `Origin` are required, `Sec-Fetch-Site` is checked when the browser sends it, and it stays mandatory in exact-rewrite proxy mode. The existing `cross_site_fetch_metadata_403` test already accepts an absent header; Task 24a adds `lan_change_without_fetch_metadata_accepted`. | DESIGN 14.13; PLAN Task 24a |
| P121-C3 Generators | A bounded, disclosed rule instead of a silent exemption: generators shipped by the `systemd` package, in both the installed and the downloaded version and downloaded by apt from a configured repository, do not refuse the change; a generator from any other package still does. After the package step, the live check also reads every generated unit (`/run/systemd/generator*`); an unsafe one sends the item to restore and is reported. The honest limit is stated: systemd's own generated units are checked only after installation, so the rule trusts the distribution's `systemd` package. Both the exemption and this rule are marked designer's changes, awaiting the owner with the sixth addition. The test is now `systemd_package_upgrade_planned_under_bounded_rules`, with `generator_from_other_package_refused` and `generated_unit_with_reboot_action_fails_live_check`. | DESIGN 14.4, 14.13; PLAN Task 27 |

**Non-blocking notes Astra listed**

| Item | Response | Where |
|---|---|---|
| Task 24a session tests | Added `password_activation_races_automatic_session`, `sessions_end_on_enable_reset_and_survive_restart_by_mode` and `settings_offers_no_password_in_proxy_mode`. 14.13 now says proxy mode keeps its own sign-in and Settings offers no password there. | DESIGN 14.13; PLAN Task 24a |
| `apt-install` planning | Task 27 now spells out its own plan, coverage first, and the plan and unit check repeated immediately before it runs. Additional npm packages cover their directory and bin links. | DESIGN 14.13; PLAN Task 27 |
| Saved-package cap | If no file can be removed to make room, the new copy is not saved and the row falls back to the other sources. Tested by `apt_keep_skips_copy_when_cap_cannot_be_met`. | DESIGN 14.13; PLAN Task 27 |
| Rebuild fixture | `udpi-wt-gone` now removes the old version from the local repository, the apt cache and the saved store, and runs `apt-get update`. | PLAN Task 27 |
| Task 32 first run | Step 4 now opens the page with no password, the default. | PLAN Task 32 |

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. The CSRF code in
`crates/ud-web/src/csrf.rs` was read to confirm `Sec-Fetch-Site` is
optional outside exact-rewrite proxy mode. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
