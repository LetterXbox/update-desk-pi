# GPT-6 Astra review P162: Task 27 Part C2b, trigger recipients

- **Review:** GPT-6 Astra, round P162 (2026-11-02), in its own worktree,
  of `git diff b305b87..0be3cd3`: the fixes for review P161 of PLAN M8
  Task 27 Part C2b, which stated the allowance for dpkg's trigger
  processing of installed, unchanged packages, corrected the repair text,
  fixed the archive store's accounting and rejected duplicate keep
  results. Part D, Part E and the open owner question on systemd 257's own
  targets were out of scope. Code read only; the reviewer did not compile
  or run the tests.
- **Verdict:** **changes required**, with two findings (P162-C1, C2) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`0be3cd3`.

---

## Part 1 — Review text (P162)

> **CHANGES REQUIRED**
>
> 1. **P162-C1 — High: the trigger allowance permits an update-caused reboot without approval.**
>
>    References: update-desk/docs/DESIGN.md:6519, update-desk/docs/DESIGN.md:6548, update-desk/docs/REQUIREMENTS.md:216.
>
>    The allowance is consistent with the narrower scope of checking files an apt change brings in. It does not, however, preserve the requirement that rebooting needs new owner approval.
>
>    Concrete scenario: a checked producer activates an installed consumer’s trigger. The consumer’s ordinary postinst restarts its service, whose existing unit has `FailureAction=reboot`. The restart fails and systemd reboots. No package file needed to change, no package needed to be hostile, and no concurrent administrator action was required. The consumer can retain the same version/status and remain outside the live check. An existing timer *could* have started it independently, but here the authorized update caused the activation.
>
>    This finding concerns the allowance for **all apt verbs that run dpkg**, including the proposed restore behavior, rather than repair alone.
>
>    **Suggested fix:** defer implicit trigger processing, identify and unit-check actual recipients before processing them, and refuse when that processing cannot be bounded to checked recipients. Cover apt’s ConfigurePending path as well. Add a producer/consumer regression with an unchanged consumer owning an unsafe service.
>
> 2. **P162-C2 — Medium: reconciliation can silently undercount archives after an I/O failure.**
>
>    References: update-desk/crates/ud-root/src/store.rs:127, update-desk/crates/ud-root/src/store.rs:335, update-desk/crates/ud-root/src/store.rs:370.
>
>    `reconcile` relies on `inventory` returning an error when accounting cannot be established. But `inventory` silently skips an entry when `symlink_metadata` fails.
>
>    Concrete scenario: the store is nearly full; saving an archive reaches rename but directory sync fails. During reconciliation, metadata lookup for another large `<sha256>.deb` returns an I/O error. Inventory returns `Ok` without counting that archive, so the next package is admitted even though the files present exceed 2 GiB. The new fallback never runs.
>
>    **Suggested fix:** propagate metadata failures for archive-shaped entries instead of treating them as absent. Preserve an explicit “accounting unknown” state that prevents further saves until a complete inventory succeeds. Add a regression injecting an archive metadata failure during reconciliation.
>
> Non-blocking notes:
>
> - **P161-C3 is closed.** Duplicate package/version results are rejected, with meaningful negative coverage in both protocol validation and the desk client.
> - **The two original P161-C2 scenarios are addressed.** Replacement accounting subtracts the destination size; failures in the sidecar/rename/sync chain reach reconciliation. The new tests exercise those scenarios, but not incomplete inventory.
> - The corrected repair database-comparison description matches `snapshot` and `configure_pending` at update-desk/crates/ud-root/src/step.rs:511 and update-desk/crates/ud-root/src/step.rs:546.
> - The live-check membership description substantially matches `Checked::units` and `live_check`. Two wording details deserve precision: templates are represented by their loaded instances; repair calls `finish` once after configure and any subsequent apt step, rather than between them. References: update-desk/crates/ud-root/src/units/show.rs:329, update-desk/crates/ud-root/src/step.rs:595, update-desk/crates/ud-root/src/step.rs:611.
> - Setting `total` to the limit does not literally ensure “nothing more is saved”: equal-size or shrinking replacements can still pass the subtraction-based check. References: update-desk/crates/ud-root/src/store.rs:335 and update-desk/crates/ud-root/src/store.rs:376.
> - The fault-file access is gated by `test-hooks`. I found no private operational material or additional regressions in the scoped diff.
>
> The review was read-only. No files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

Both findings and the notes are accepted. The P161 allowance for trigger
processing is withdrawn: dpkg now runs no trigger script of a package the
unit check has not judged. The systemd 257 rule is unchanged and still
awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P162-C1 The trigger allowance permits an update-caused reboot | Trigger processing is deferred and checked, for every apt verb that runs dpkg (`apt-upgrade`, `apt-install`, `apt-repair`, and later Part D's apt restore). The package step passes `DPkg::NoTriggers=true`, `DPkg::ConfigurePending=false` and `DPkg::TriggersPending=false`. The repair's configure is `dpkg --no-triggers --configure -a`. After each dpkg run of ours that succeeds, a trigger stage runs in up to 8 rounds. Each round reads dpkg's database and takes the packages with pending triggers (`t`). It unit-checks each one not yet judged at its installed version, with nothing downloaded, before any of its scripts runs. A refusal stops the stage and names the package. The recipients' units join the live check. Then `dpkg --no-triggers --triggers-only <recipients>` runs only the named packages' triggers; whatever they activate is only recorded, for the next round. After every dpkg run, the database is compared with before. A package the run did not act on may only gain a recorded activation or lose an awaited one, at the same version. Anything else is `apt_transaction_mismatch`. Recipients left after the last round, or any unfinished work at the end, are `dpkg_pending_work`. Tests: an unchanged `demo-consumer` owning a unit with `FailureAction=reboot` is refused after the package step, and its trigger never runs. A safe consumer is processed and live-checked. A cascade takes a second round, and an unsafe second recipient is refused. Exhausting the rounds, a version change during a round and a failed trigger run each refuse. In a repair, a package the configure leaves at `t` goes to the trigger stage. | `ud-root/src/{apt.rs, step.rs}`, stub, tests, DESIGN 14.4 |
| P162-C2 Reconciliation can undercount after an I/O failure | The store reads only `<sha256>.deb` and `.json` names. For those, a metadata or read failure is now an error, not an absence; so is a failure looking up the archive a sidecar names, unless it doesn't exist. The store's size is now known or unknown. If the re-count after a failure part-way through a save also fails, the size is unknown, and every later package in that run is `no_room` before any download, whatever its size. Test: `apt_keep_refuses_later_saves_once_the_store_size_is_unknown` injects a metadata failure during reconciliation (a `test-hooks` fault); the next package is `no_room` and never downloaded. | `ud-root/src/{store.rs, hooks.rs}`, tests |
| Note: equal or smaller replacements after an unknown count | Answered by the unknown size above: nothing more is saved, whatever its size. | `ud-root/src/store.rs` |
| Note: wording of the live-check membership | DESIGN now says that a template is read through its loaded instances, and that a repair calls `finish` once, after the configure and any following apt step. | DESIGN 14.4 |
| Notes: P161-C3, the P161-C2 scenarios, the repair comparison | No change needed. The repair comparison is now the shared comparison above. It is also stricter: a pending package must keep its version. | — |

### Notes

- **Designer's calls:**
  - at most 8 trigger rounds;
  - `no_room` when the store's size is unknown;
  - one unit-check call per recipient, so that a refusal names the right
    package;
  - the database comparison rules above;
  - a package with pending triggers that is at two versions, has no
    version or has an error flag refuses as `dpkg_pending_work`.
- **Considered, not built:** predicting recipients at plan time from the
  downloads' file triggers and declared `activate` lines. Maintainer
  scripts can call `dpkg-trigger`, and nothing can predict what they
  activate. The check after the package step is the one that decides.
- **A consequence for the owner's systemd 257 question:** on Debian 13,
  `systemd` declares trigger interest in `libc-upgrade`,
  `/usr/lib/sysctl.d`, `/usr/lib/binfmt.d` and `/usr/lib/systemd/catalog`.
  So a `libc6` upgrade, or any package shipping a file there, makes
  `systemd` a recipient. While the question is open, `systemd`'s installed
  files refuse the unit check, and that refusal comes after the package
  step:
  - the transaction's packages are installed and configured;
  - `systemd`'s triggers stay pending;
  - a later `apt-repair` refuses for the same reason;
  - the owner processes the triggers by hand, outside the desk.

  DESIGN 14.4 records this. No systemd exemption was added.
- **VM stage, added:**
  - apt honours the three options;
  - `dpkg --no-triggers --triggers-only <pkg>…` runs exactly the named
    packages' triggers, once each, and only records new activations;
  - what `--no-triggers --configure -a` does with a pending package's own
    triggers;
  - packages at `t` or `W` satisfy dependencies within the step.
- A dpkg run of ours that fails gets no trigger stage. The triggers it
  recorded stay pending, for a later `apt-repair` or the owner.
- PLAN Task 27 gains a P162 note.
- **Corrected after review P163:** the response to P162-C1 says that a
  package at `W` runs none of its scripts and that only `t` needs
  checking. That is wrong: a package with both pending and awaited
  triggers is at `W`, and dpkg still processes its pending ones. Deferring
  triggers also did not bound what dpkg runs, since dpkg processes the
  triggers a `W` dependee awaits early. Recipients now come from the
  trigger fields, and await-interest packages are checked before the
  step. See `astra-p163.md`.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean,
  and also clean for `ud-root` without the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1593 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 105 root-ns tests ran through `bwrap` and passed, none skipped;
- the release build of `ud-root` contains none of the test-hook strings,
  including the new metadata fault.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
