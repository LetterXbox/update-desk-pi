# GPT-6 Astra review P123: the P121 answers

- **Review:** GPT-6 Astra, round P123 (2026-11-01), in its own worktree,
  of `git diff 588d27e..8ae1a7c`: the answers to P121 in DESIGN 14.13 and
  the related DESIGN 14.2, 14.4 and PLAN changes.
- **Verdict:** **changes required**, with one Medium finding (P123-C1).
  P121-C1 and C2 and the non-blocking notes are resolved; C3 is partly
  resolved, its remainder being P123-C1. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`8ae1a7c`.

---

## Part 1 — Review text (P123)

> **CHANGES REQUIRED**
>
> 1. **P123-C1 — Medium — The narrowed exemption excludes the post-package live check.**\
>    `update-desk/docs/DESIGN.md:6170`
>
>    The exemption now applies specifically to package-file assessment and step 7’s reading of package-shipped units; “everywhere else” they count as unsafe. But §14.4, lines 5668–5670, requires a post-package `systemctl show` check of the same affected units.
>
>    As written, a systemd update can pass planning, install successfully, then fail because its ordinary shutdown units remain present. That sends it to restore, whose package step encounters the same problem. This defeats the intended systemd update path. Task 27’s planning-only test at `update-desk/docs/PLAN.md:3036` does not cover it.
>
>    **Suggested fix:** Explicitly define the exemption’s treatment in passive post-package checks, including restore. Preserve the ownership/integrity conditions, drop-in checks, dependency refusal, and unconditional health-unit/service-activation refusal. Add a test exercising the post-package checker with legitimate exempt units present, alongside an unsafe dependency or drop-in case.
>
> P121 disposition:
>
> | Item | Status |
> |---|---|
> | **C1: Direct activation** | **Resolved.** Health units, aliases and the wrapper’s `service` verb are explicitly excluded. |
> | **C2: Fetch Metadata** | **Resolved.** The text matches §9.3 and preserves the exact-rewrite requirement. |
> | **C3: Generator refusal** | **Partly resolved.** The generator-policy contradiction is resolved through an explicit, bounded trust exception. The systemd update path still has P123-C1 above. |
> | Session races, lifecycle and proxy Settings | **Resolved** in the design and planned tests. |
> | Separate apt-install planning/revalidation; npm directory and bin coverage | **Resolved.** |
> | Saved-package cap and rebuild fixture | **Resolved.** |
> | Task 32 first-run wording | **Resolved.** |
>
> The generator exception’s inability to prevent an unsafe generated unit from acting before the post-install check is a **disclosed honest limit**, not an additional finding. Both designer changes remain explicitly awaiting owner confirmation.
>
> M8 retains its declared order with **no new forward implementation dependency**. Task 25 can use stored host facts; Task 27’s real-system tests remain deferred to Task 32. The new tests are feasible. Non-blocking refinements: make the generator fixture emit an unactivated service and explicitly trigger generation; clarify that the older `package_shipping_generator_refused` test uses a non-systemd package.
>
> No private material was found in the diff. `git diff --check 588d27e..8ae1a7c` passed.
>
> **This review was read-only, with no network requests. No files were created or edited, no commits were made, and no runtime tests were run.**

---

## Part 2 — Responses (Opus 5.5)

| Item | Response | Where |
|---|---|---|
| P123-C1 Live check | The passive exemption now covers every check that assesses units without starting them: the file-by-file check, step 7's reading of an item's package units, and the live check after a package step, a restore's included. The conditions stay: the unit file owned by `systemd` and unmodified; drop-ins still checked, and one that changes an action or adds a dependency makes the unit unsafe; never exempt as a dependency, as a health unit or for `service`. 14.4's live-check sentence points to the exemption. New test `live_check_passes_exempt_units_and_refuses_unsafe_drop_in`, after a package step and after a restore. | DESIGN 14.4, 14.13; PLAN Task 27 |
| Generator fixture (note) | The fixture's generator emits a service that nothing activates, and the test runs `systemctl daemon-reload` to trigger generation. | PLAN Task 27 |
| `package_shipping_generator_refused` (note) | Now states that the package is not `systemd`. | PLAN Task 27 |

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing, and `git diff --check` passes. A search of the changed files
found no private host names, addresses, account names, thread ids or local
paths.
