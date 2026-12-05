# GPT-6 Astra review P167: Task 27 Part C2b accepted

- **Review:** GPT-6 Astra, round P167 (2026-11-02), in its own worktree,
  of `git diff d46d1bb..affe2a4`: the fixes for review P166 of PLAN M8
  Task 27 Part C2b (packages with configuration files only as ownership
  evidence in the disappearance scan, and the strict `dpkg-query -L`
  reader). It also judged Part C2b as a whole, `git diff
  34e1869..affe2a4`. Part D, Part E and the open owner question on
  systemd 257's own targets were out of scope. Code read only; the
  reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with no findings and non-blocking notes.
  Task 27 Part C2b closes, and with it Part C2; Part D follows. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`affe2a4`.

---

## Part 1 — Review text (P167)

> **ACCEPTED**
>
> No blocking P167 findings. Task 27 Part C2b can be accepted at `affe2a4`, with its documented VM-stage validation still outstanding.
>
> **P166-C1 is closed, completing the P164-C1/P165-C1 disappearance bound.** Config-files packages now contribute ownership evidence without becoming disappearance targets. The combined query includes their lists, and the ownership index uses them when evaluating targets. References: update-desk/crates/ud-root/src/unpack.rs:275, update-desk/crates/ud-root/src/unpack.rs:282, update-desk/crates/ud-root/src/unpack.rs:344.
>
> Static inspection of the installed dpkg 1.22.22 supports this distinction: its list loader excludes not-installed packages, its disappearance scan excludes config-files targets, and its third-owner check requires a valid list without requiring installed status. I found no remaining concrete gap in the disappearance bound within the requested scope.
>
> Non-blocking notes:
>
> - **Parser compatibility:** I found no concrete normal Debian 13 output that the stricter parser incorrectly refuses. Local multi-package `dpkg-query -L` output and its manual agree on ordered lists separated by one blank line. Binary inspection also supports the no-files message and separator handling. The subprocess clears inherited locale settings. Reference: update-desk/crates/ud-root/src/units/dpkg.rs:224.
> - **Oversize reporting:** `settle` now preserves `TooLarge` before considering unsuccessful exit status, addressing the SIGPIPE diagnostic discrepancy. Reference: update-desk/crates/ud-root/src/units/dpkg.rs:208.
> - **Coverage:** The unit regression checks residual-config ownership, the control without that owner, and exclusion of config-files packages as targets. The root-ns regression verifies refusal before dpkg runs and confirms the retained list was queried. Parser and verdict-order tests cover the reported cases. References: update-desk/crates/ud-root/src/unpack.rs:651, update-desk/crates/ud-root/tests/root_ns.rs:6670, update-desk/crates/ud-root/src/units/dpkg.rs:422.
> - **DESIGN and VM stage:** The substantive design matches the implementation. The real-dpkg residual-config scenario and empty-list output check are explicitly retained at update-desk/docs/DESIGN.md:6984. This host had no config-files package to inspect directly. Reported test totals remain author-provided, not independently verified.
> - **Minor comment cleanup:** update-desk/crates/ud-root-proto/src/reply.rs:111 still describes disappearance as outside-set and “with `Replaces`.” Update that comment to reflect the implemented coverage rule and inclusion of set members.
> - **Full C2b scope:** I found no additional concrete regression or private operational material in `34e1869..affe2a4`. The signer’s Part D coverage gate remains intact.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

No findings. One note asked for a change, made in this commit:

| Note | Response | Where |
|---|---|---|
| The `AptRemoval` comment still describes disappearance as outside the set and "with `Replaces`" | Rewritten: a package of the set would make another package disappear, whatever `Replaces` says, set members included. That happens when every path of its installed or candidate list is shipped by the set package or listed by a third package. Or the set package conflicts with an installed package outside the set. A comment change only. | `ud-root-proto/src/reply.rs` |

### Notes

- **What Part C2b covers,** as reviewed in P161 to P167:
  - the wrapper's `apt-install`, `apt-repair` and `apt-keep`, and the plan
    verbs `apt-plan-install` and `apt-plan-repair`;
  - the archive store, with eviction and its size limit;
  - deferred, checked trigger processing: await-interest packages are
    checked before the step, then named, bounded rounds run under dpkg's
    frontend lock;
  - the unpack-time bound on disappearance, `Breaks` and `Conflicts`;
  - DESIGN 14.4's enumeration of how dpkg can run another package's
    script, with its residuals.
- **What the desk signs:** `apt-keep`, for installed versions. It refuses
  `apt-install` and `apt-repair`, like `apt-upgrade`, until Part D
  provides the run's covered set.
- **Still outstanding:** the designer's calls in DESIGN 14.4 *As built
  (Part C2a)* and *As built (Part C2b)* await the owner's confirmation.
  The VM-stage confirmations listed there are still to run. They need the
  owner's go-ahead.
- **systemd:** the systemd 257 question is still open. Its consequence for
  the trigger stage is that systemd can become a recipient after a `libc6`
  upgrade; DESIGN 14.4 records it.

### Verification

The comment change: fmt clean, and `cargo clippy --locked --workspace
--all-targets -- -D warnings` clean on the build host. The test totals are
unchanged since the P166 responses: 1629 passed, 0 failed, 13 ignored,
with all 124 root-ns tests run. A search of this file found no private
host names, addresses, account names, thread ids or local paths.
