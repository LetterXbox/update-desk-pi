# GPT-6 Astra review P191: the card checker's systemd root units

- **Review:** GPT-6 Astra, round P191 (2026-11-07), in its own worktree,
  of `git diff 2e2fd94..ff24e98`: a regression-class fix to the accepted
  Task 25 card checker, made by Opus 5.5 through a helper session. The
  checker refused every unit name starting with `-`, so it never
  acquired `-.mount` and `-.slice`, and step 7 came out unavailable for
  every ordinary service on a stock Debian 13 host. Exactly these two
  root units are now accepted. The reviewer confirmed the bug read-only
  on the installed systemd 257. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **accepted**, with three low-severity notes (P191-C1 to
  C3), none blocking. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `ff24e98`.

---

## Part 1 — Review text (P191)

> **ACCEPTED**
>
> No blocking findings in `2e2fd94..ff24e98`. The fix resolves the reported regression without weakening step 7’s refusal behavior.
>
> - **Bug confirmed read-only.** On installed systemd 257, both `dbus.service` and `ssh.service` reach `sysinit.target → local-fs.target → -.mount` and `system.slice → -.slice`. Each observed closure contained 74 units; the old predicate rejected exactly the two root units, and the new predicate rejected none. Both root units were loaded.
> - **Checker coverage is sufficient.** The shared predicate covers package definitions, package drop-ins, inventory filtering and dependency acquisition. Parsing retains the names, and lookup compares exact names and aliases. Escaped names, instances, templates and systemd’s documented name characters remain accepted, apart from the intentionally refused other leading-dash names. References: update-desk/crates/ud-adapters/src/checker.rs:1234, update-desk/crates/ud-adapters/src/checker.rs:1254, update-desk/crates/ud-adapters/src/checker.rs:1834, update-desk/crates/ud-core/src/checker.rs:2301.
> - **No option-injection path found.** Checker queries, wrapper property queries, loaded-instance queries, service status and service actions put `--` before supplied names. The exceptions in `systemd.rs` operate exclusively on generated `ud-req-<id>.service` names. References: update-desk/crates/ud-adapters/src/checker.rs:1762, update-desk/crates/ud-adapters/src/checker.rs:1812, update-desk/crates/ud-root/src/units/show.rs:318, update-desk/crates/ud-root/src/units/show.rs:437, update-desk/crates/ud-root/src/service.rs:544, update-desk/crates/ud-root/src/service.rs:603, update-desk/crates/ud-root/src/systemd.rs:146, update-desk/crates/ud-root/src/systemd.rs:182.
> - **Membership and exemptions remain intact.** A packaged root slice becomes an additional reboot-check subject. It cannot become a service inventory member: inventory requires `.service`, and membership uses exact unit/template matching. Neither root unit enters the unchanged 14.13/decision 44 exemption lists. References: update-desk/crates/ud-adapters/src/checker.rs:1688, update-desk/crates/ud-core/src/checker.rs:2432, update-desk/crates/ud-core/src/checker.rs:3799, update-desk/crates/ud-core/src/machine.rs:77.
> - **Tests appropriately target the regression.** Static inspection confirms coverage of both acquired roots, safe acceptance, reboot actions on the roots, argument separation, refused dependencies and package-file extraction. DESIGN and PLAN agree with the implementation except for the packaging statement below. No private operational material was introduced in the diff.
>
> Non-blocking notes:
>
> 1. **P191-C1 — Low: qualify the root-slice packaging claim.**\
>    References: update-desk/docs/DESIGN.md:5423, update-desk/docs/PLAN.md:5454, update-desk/crates/ud-adapters/src/checker.rs:2644.\
>    On this Debian 13 installation, the systemd package file list contains no `-.slice`, while `systemctl show` reports it loaded with an empty `FragmentPath`. The unconditional wording incorrectly implies it always becomes a package subject. Suggested fix: say “when a package ships `-.slice` or a drop-in for it,” and describe the test list as synthetic. Dependency acquisition works either way.
>
> 2. **P191-C2 — Low, pre-existing: `complete` still does not mean every dependency was acquired.**\
>    References: update-desk/crates/ud-adapters/src/checker.rs:1834, update-desk/crates/ud-adapters/src/checker.rs:1846, update-desk/crates/ud-core/src/checker.rs:3926.\
>    Yes, acquisition previously marked the walk complete after silently skipping the root names. It still does so for a refused dependency such as `-x.service`. Step 7 independently follows the retained dependency and refuses missing facts, so this cannot produce acceptance. Suggested follow-up: track skipped dependencies explicitly, or clarify the flag’s narrower meaning and assert that behavior in the refused-name test.
>
> 3. **P191-C3 — Low: remove the unused competing grammar.**\
>    References: update-desk/crates/ud-root-proto/src/grammar.rs:162, update-desk/crates/ud-root/src/units/names.rs:46.\
>    Repository-wide references confirm the proto predicate is used only by its own tests. Future reuse would incorrectly reject root units and escaped names accepted by the wrapper. Prefer removing the unused function and tests; alternatively align it with the intended grammar before introducing callers.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

The review is accepted as written. The three low-severity notes are
taken up in a follow-up change.

| Note | Response | Where |
|---|---|---|
| P191-C1 qualify the root-slice packaging claim | Wording to be changed to "when a package ships `-.slice` or a drop-in for it", with the test list described as synthetic. | `docs/DESIGN.md`, `docs/PLAN.md`, `ud-adapters/src/checker.rs` |
| P191-C2 `complete` does not mean every dependency was acquired (pre-existing) | Step 7 refuses missing facts, so this cannot produce acceptance. The follow-up tracks refused dependency names explicitly: a walk that refused one is not complete, so step 7's reason says the closure is incomplete (still monitor only), and the refused-name test asserts it. | `ud-adapters/src/checker.rs`, tests |
| P191-C3 remove the unused competing grammar | The unused `ud_root_proto::grammar::unit_name_ok` and its tests are to be removed in the follow-up. | `ud-root-proto/src/grammar.rs` |

### Notes

- The root-units fix is closed.
- This change touches documentation only, so the fix's verification stands: 1873 passed, 0 failed, 13 ignored; all 302 root-ns tests passed.
