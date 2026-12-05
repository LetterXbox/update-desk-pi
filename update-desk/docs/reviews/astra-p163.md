# GPT-6 Astra review P163: Task 27 Part C2b, the trigger boundary

- **Review:** GPT-6 Astra, round P163 (2026-11-02), in its own worktree,
  of `git diff 0be3cd3..aa36531`: the fixes for review P162 of PLAN M8
  Task 27 Part C2b, which replaced the trigger allowance with deferred,
  checked trigger processing and gave the archive store an unknown size.
  Part D, Part E and the open owner question on systemd 257's own targets
  were out of scope. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required**, with two findings (P163-C1, C2) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`aa36531`.

---

## Part 1 — Review text (P163)

> **CHANGES REQUIRED**
>
> 1. **P163-C1 — High: `--no-triggers` does not establish the required execution boundary.**
>
>    References: update-desk/crates/ud-root/src/apt.rs:172, update-desk/crates/ud-root/src/step.rs:519, update-desk/crates/ud-root/src/step.rs:598, update-desk/crates/ud-root/src/step.rs:739, update-desk/crates/ud-root/src/bin/stub.rs:594, update-desk/docs/DESIGN.md:6631.
>
>    The three apt options suppress ordinary deferred processing and apt’s final pending passes, but dpkg can process triggers to satisfy dependencies despite `--no-triggers`. Static inspection of the locally installed dpkg 1.22.22 confirms dependency-driven trigger processing, including the Pre-Depends path.
>
>    **Failure scenario:** checked producer P activates an await trigger belonging to unchanged, unchecked consumer C. P becomes triggers-awaited. Another checked package Q pre-depends on P. While unpacking Q, dpkg processes C’s trigger to satisfy that pre-dependency. C’s postinst can restart its unsafe service before `step::triggers` gets control. C can finish installed at its original version, leaving no recipient for the later check. The analogous dependency-resolution issue must also be addressed for the wrapper’s direct dpkg calls.
>
>    An after-the-fact database comparison cannot prevent this; an unchanged final version/status can conceal it entirely. **P162-C1 remains open.**
>
>    The stub conceals this gap: it treats the presence of `DPkg::NoTriggers=true` as sufficient to suppress implicit execution. Consequently, update-desk/crates/ud-root/tests/root_ns.rs:5250 verifies the wrapper’s response to an already-deferred recipient, not that real dpkg always defers that recipient.
>
>    **Suggested fix:** establish a deterministic bound on every package dpkg can execute, including dependency-driven trigger consumers, and check them before execution; refuse when that bound cannot be established. Add Depends and Pre-Depends producer/consumer regressions. Update the stub and VM-stage requirements to cover forced trigger processing during unpack/configure and named trigger runs, rather than assuming deferred states satisfy dependencies.
>
> 2. **P163-C2 — Medium: recipient selection incorrectly equates pending triggers with status `t`.**
>
>    References: update-desk/crates/ud-root/src/step.rs:662, update-desk/crates/ud-root/src/step.rs:716, update-desk/crates/ud-root/src/apt.rs:298, update-desk/docs/DESIGN.md:6573.
>
>    A package can have both pending and awaited triggers; its status is then `W`. The local dpkg specification states this explicitly at /usr/share/doc/dpkg/spec/triggers.txt:113. DESIGN’s assertion that `W` packages run none of their scripts is therefore incorrect.
>
>    **Failure scenario:** two consumers each have pending triggers and await the other’s processing, but their handlers would complete without further activation. Both appear as `W`. `recipients` returns an empty set and `triggers` immediately returns `dpkg_pending_work`, although bounded, checked named processing could make progress. This need not be an endlessly reactivating trigger loop.
>
>    The comparison also cannot establish the documented claim that an unnamed package’s pending triggers were preserved: it reads only version/status, so processing a `W` package’s own pending triggers can remain invisible while it still awaits another package.
>
>    **Suggested fix:** read `Triggers-Pending` and `Triggers-Awaited`, select actual pending-trigger recipients including those at `W`, and align comparison rules with that evidence. Add mixed pending/awaited fixtures and correct DESIGN. Status-only comparisons should not be described as evidence that no script ran.
>
> Non-blocking notes:
>
> - **P162-C2 is closed by inspection.** Archive-shaped metadata failures propagate; failed reconciliation sets the size to `None`; later saves return `no_room` before download, including replacements. Hash-confirmed `already_saved` remains read-only. References: update-desk/crates/ud-root/src/store.rs:139, update-desk/crates/ud-root/src/store.rs:321, update-desk/crates/ud-root/src/store.rs:396.
> - The new fault access is gated by `test-hooks`, both at module inclusion and call site. Its regression exercises failed reconciliation and absence of the next download. References: update-desk/crates/ud-root/src/lib.rs:49, update-desk/crates/ud-root/src/store.rs:424, update-desk/crates/ud-root/tests/root_ns.rs:5782.
> - `Judged`’s package/version reuse is consistent with the accepted file-checking model: candidate files and repair-pending files were already judged, and recipient units accumulate for the live check. I found no separate skip defect within that model.
> - The stub tests meaningfully cover refusal, cascades, round limits, comparison failures and live-check membership for their prescribed snapshots. They do not validate dpkg’s dependency or mixed-trigger semantics.
> - DESIGN broadly matches the implemented ordering. Its VM list names the principal assumed semantics, but the dependency assumption needs correction as described above.
> - I found no additional regressions or private operational material in the scoped diff. Excluded owner decisions and accepted designs were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

Both findings are accepted. Review P162 was right to reject the
allowance, and P163 is right that deferring triggers alone does not
bound what dpkg runs. The P162 claim that a package at `W` runs none of
its scripts was wrong (see the correction note in `astra-p162.md`). The
systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P163-C1 `--no-triggers` does not bound execution | The bound comes from dpkg's own specification. A package at `t` satisfies Depends and a package at `W` does not (triggers.txt, the overview table and *Details - triggering package*). dpkg processes triggers early, despite `--no-triggers`, only to make a `W` dependee usable, and only for the packages that dependee awaits. A package becomes `W` only by activating a trigger whose interest is await-type: an `interest-noawait` makes every activation noawait (deb-triggers(5)). So the installed packages dpkg can run outside the wrapper's control are those holding an await interest in dpkg's trigger interest database. The new `interest.rs` reads `/var/lib/dpkg/triggers` strictly: root-owned regular files only, bounded, every line parsed, an empty `Unincorp`. Anything else is the new refusal `trigger_interests_unreadable`. Before the package step, before the repair's configure and before its `-f install`, every await-interest package not yet judged is unit-checked at its installed version, with nothing downloaded. A refusal there comes before anything changes. Their units join the live check whether or not their triggers run. The judged set is recorded in `<id>.checked`. `apt-verify` re-reads the interests under apt's lock and refuses (sticky) if an await-interest package is not judged. The configure re-reads just before dpkg, and every dpkg run of ours re-reads after. Tests: with Depends and Pre-Depends variants, an unsafe await-interest consumer is refused before any `apt-get install`, with the outcome unchanged. A safe one is judged, force-run during the step and live-checked. A noawait consumer waits for a named round. The hook refuses an await-interest package that appears after planning. Repair cases cover the configure and the `-f install`. A malformed `File`, a link, and a non-empty or missing `Unincorp` each refuse. | `ud-root/src/{interest.rs, step.rs, verify.rs, checks.rs, apt.rs}`, stub, tests, DESIGN 14.4 |
| P163-C2 Pending triggers equated with status `t` | The status query now also reads `${Triggers-Pending}` and `${Triggers-Awaited}`, strictly. A recipient is any package with pending triggers, at `t` or `W`. Pending work before a step now includes any non-empty trigger list. The database comparison works on the full record. A package outside the run may only gain pending triggers at the same version; its awaited list may shrink only when the package it awaited was processed or judged. The run's own packages and judged await-interest packages may change at the same version. DESIGN no longer calls the comparison evidence that no script ran. It is a consistency check after the fact; the check beforehand and the named rounds bound what runs. Tests: a `W` package with pending triggers is processed. Two consumers awaiting each other are finished in one named round. A `W` package whose own pending triggers are processed while it still awaits is caught by the comparison (unit test). | `ud-root/src/{apt.rs, step.rs}`, tests, DESIGN 14.4 |
| Note: the stub did not model dpkg's dependency semantics | The stub now runs a forced trigger for an await-interest consumer whose activator another package of the step Depends or Pre-Depends on, whatever `--no-triggers` says. The semantics themselves are VM-stage items. | stub |
| Note: DESIGN's VM list | Now lists the assumptions the bound stands on (below). | DESIGN 14.4 |
| Notes: P162-C2, the fault hook, `Judged` | No change needed. Effect-set packages now count as judged at both their installed and candidate versions. | — |

### Notes

- **Named rounds and dpkg's cycle detection:** triggers.txt (*apt and
  aptitude*) warns package managers against `dpkg --triggers-only
  <package>` and `--no-triggers --configure <package>`, because it may
  defeat dpkg's cycle detection. The named rounds stay: they are the only
  way to check a recipient before its script runs. The 8-round bound and
  the database checks replace dpkg's cycle detection, and a cycle ends as
  `dpkg_pending_work` instead of dpkg's config-failed. DESIGN 14.4 says
  so.
- **systemd:** `systemd`'s trigger interests on Debian 13 are all
  noawait. The check before the step adds no systemd exposure, and the
  P162 consequence (systemd as a recipient after the step, while the
  owner's systemd 257 question is open) stands unchanged.
- **The cost:** a host where an await-interest package owns a unit that
  fails the check refuses every apt verb that runs dpkg. It refuses up
  front, before anything changes.
- **Designer's calls:**
  - the interest database's bounds: 4096 entries, 1 MiB per file,
    16 MiB in all;
  - a missing `Unincorp` refuses, and a missing `File` reads as no file
    interests;
  - interest files have no empty lines and every line ends with a
    newline;
  - packages at `c` or `n` are skipped, since dpkg activates triggers
    only for packages whose files are on disk;
  - judged await-interest packages are compared like the run's own
    packages;
  - the repair's `-f install` rewrites `<id>.checked` with the updated
    judged set.
- **VM stage, added:**
  - `W` satisfies neither Depends nor Pre-Depends, and `t` does;
  - forced processing reaches only the packages a `W` dependee awaits;
  - a noawait interest always wins;
  - the interest database's format and `dpkg-query`'s two trigger
    fields;
  - `--triggers-only` processes a `W` package's pending triggers and
    finishes mutual awaits in one run.
- One requested regression is a unit test only: a judged await-interest
  package losing a pending entry during the step is accepted, and an
  unjudged one refused. Pending work is refused before every step, so no
  namespace scenario starts with pending triggers.
- PLAN Task 27 gains a P163 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean,
  and also clean for `ud-root` without the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1603 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 111 root-ns tests ran through `bwrap` and passed, none skipped;
- the release build of `ud-root` contains none of the test-hook strings.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
