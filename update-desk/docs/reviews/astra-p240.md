# GPT-6 Astra review P240: Task 28c Part A, owner decision 54 (sleep units)

- **Review:** GPT-6 Astra, round P240 (2026-11-11), in its own worktree,
  of `git diff d6fabb3..2c49c16`: owner decision 54, made by Opus 5.5
  through a helper session. systemd's nine sleep units join both
  special-unit lists, Pi's screen classes the sleep verbs with reboot, and
  step 7 skips a masked subject. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with one medium finding and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`2c49c16`.

---

## Part 1 — Review text (P240)

> **CHANGES REQUIRED**
>
> 1. **P240-C1 — Medium: Pi can forge the masked fact and bypass step 7.** The new skip at `update-desk/crates/ud-core/src/checker.rs:3941` trusts `LoadState` acquired from unsealed control-account output at `update-desk/crates/ud-adapters/src/checker.rs:1842`.
>
>    Concrete route: during a clicked system-item update, Pi prepends an `env` function to the control account’s shell startup file—the interception mechanism already documented at `update-desk/docs/PLAN.md:8486`. It rewrites only `LoadState=loaded` to `LoadState=masked` for a package subject such as `demo.service`, whose real configuration contains `FailureAction=reboot`. With a separate valid health unit, the new branch skips that subject’s action check, although the real unit remains startable. Previously, changing only this field did not bypass the action check.
>
>    The acquisition weakness predates this diff; the new shortcut makes this single-field forgery sufficient. This exceeds the accepted withholding, delay and replay residuals. Require authenticated mask evidence, or complete control-account isolation before enabling the shortcut. **The wrapper’s independent checks still block an unsafe service operation; this finding demonstrates checker admission bypass, not host suspension or reboot.**
>
> Non-blocking notes:
>
> - Both lists contain the same 27 names. The added screen verbs preserve ordinary `sleep 5`.
> - Genuine masks retain the intended subject-only scope. Health units require `loaded`; named sleep dependencies remain refused.
> - The documented drop-in restriction remains conservative. I found no additional concrete power bypass or stock Debian 13 regression in the inspected paths, and no private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P240-C1 Pi can forge the masked fact and bypass step 7 | **Fixed by narrowing the skip.** Step 7 skips a subject only when the name the desk itself asks by (from the desk's own subject list) is on the 14.13 list and it reports `LoadState=masked`. `Names=` and `Id=` are not honoured, since they come from the same output. Every other subject is judged exactly as before decision 54, so a forged mask on an ordinary unit gains nothing. On a listed unit, a forged mask spares only facts that are equally forgeable through the same account (`DropInPaths=`, `FragmentPath=`, `dpkg-query -S`, `dpkg --verify`). | `ud-core/src/checker.rs` step 7; DESIGN 14.13 *As built (owner decision 54)*, *Review P240-C1: what the unit facts can prove*; PLAN *Review P240* |

### The review's premise

"Previously, changing only this field did not bypass the action check"
does not hold. Rewriting `FailureAction=reboot` to `none` in the same
output already passed step 7 before decision 54, because step 7 cross-checks
none of its unit facts against sealed or root-read evidence. Its unit facts
(`parse_systemctl_show`), `dpkg-query -S` and `dpkg --verify` all arrive
unsealed through the control-account transport. Until PLAN Task 28b
(decision 48), the boundary is the wrapper's root checks:
- the `service` verb's `full()`, which also covers the desk's own
  `backup.stop_unit`;
- the file-by-file unit check before an apt install;
- the live check after it.

A forged step 7 can admit a card. It cannot make the wrapper start a unit
that reboots or suspends the host. DESIGN records this. No sealed fact
source was built.

### Tests

- **The review's route:** `demo.service` with `FailureAction=reboot`, a
  forged `LoadState=masked` and a separate health unit is now monitor
  only. The same holds with an `/etc` fragment, and with forged `Names=`
  of listed units.
- **A masked unlisted dependency** with `FailureAction=reboot` is monitor
  only.
- **Still pass:** masked sleep targets with a `systemd` card, and a masked
  `kexec.target`.
- **Designer's call:** a masked `reboot.target` asked by its unlisted
  alias `ctrl-alt-del.target` stays monitor only, as before decision 54.
  Masking `ctrl-alt-del.target` alone passes.

### Notes

- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2356 passed,
    0 failed, 19 ignored;
  - workspace clippy and `ud-root` clippy with and without hooks pass;
  - `ud-root` did not change, so the release scans were not rerun.
