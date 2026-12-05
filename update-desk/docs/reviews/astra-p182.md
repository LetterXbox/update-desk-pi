# GPT-6 Astra review P182: owner decision 44 (systemd 257's special-boot targets)

- **Review:** GPT-6 Astra, round P182 (2026-11-06), in its own worktree,
  of `git diff fb8f878..7235241`: owner decision 44, which adds
  `system-update.target`, `storage-target-mode.target` and
  `initrd.target` to the 14.13 list with the passive-only exemption, and
  attributes systemd's own `.wants`/`.requires` link entries of these
  targets to the package. Under the owner's exception of 2026-11-06 the
  change was written by a separate GPT-6 Astra session; the reviewer was
  told so. Part D2c's `service` effect closure, under separate review,
  was out of scope. Code read only; the reviewer did not compile or run
  the tests, and compared against the installed Debian 13 `systemd`
  package's files.
- **Verdict:** **changes required**, with three findings (P182-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `7235241`.

---

## Part 1 — Review text (P182)

> **CHANGES REQUIRED**
>
> 1. **P182-C1 — Medium: diversion handling does not establish ownership of the installed link.**\
>    References: update-desk/crates/ud-root/src/units/dpkg.rs:108, update-desk/crates/ud-root/src/units/dpkg.rs:115, update-desk/crates/ud-root/src/units/check.rs:265.
>
>    `dpkg-query --listfiles` prints the original pathname followed by its diversion annotation. `own_files()` discards the annotation but retains that original pathname.
>
>    **Failure scenario:** the battery-check enablement link is diverted, and another package supplies a root-owned replacement at the original path with the expected relative text. The parent and target unit files remain unchanged. All checks pass, so the replacement receives systemd’s exemption despite the recorded diversion.
>
>    **Suggested fix:** preserve diversion information and exclude affected paths from this exemption, including its parent/target proof. Apply equivalent protection to candidate attribution. Add installed-only, candidate and live cases with diversion annotations; merely excluding diversion destinations is insufficient.
>
> 2. **P182-C2 — Medium: candidate ownership proof ignores statoverrides.**\
>    References: update-desk/crates/ud-root/src/units/check.rs:873, update-desk/crates/ud-root/src/units/check.rs:1016, update-desk/crates/ud-root/src/units/layout.rs:352.
>
>    `candidate_dep_exempt()` checks archive ownership, but never accounts for dpkg’s statoverride database. The existing override check applies only to paths at or above search directories.
>
>    **Failure scenario:** an override changes the battery-check link’s owner to a non-root account on its next installation. The current installed link remains root-owned, and the candidate archive records root ownership. Both exemptions pass during planning. Dpkg then applies the override, and the live check rejects the resulting link only after the package change. The candidate proof therefore accepts a state that fails its own ownership requirement.
>
>    **Suggested fix:** reject relevant overrides before granting the new exemption, using pathname matching that handles these complete paths and merged-`/usr` spellings. Cover the link and both supporting files. Add a pending-override test where current metadata still appears acceptable.
>
> 3. **P182-C3 — High: the live exemption can follow a redirected dependency directory while verifying the wrong target.**\
>    References: update-desk/crates/ud-root/src/units/show.rs:392, update-desk/crates/ud-root/src/units/show.rs:453, update-desk/crates/ud-root/src/units/check.rs:146, update-desk/crates/ud-root/src/units/check.rs:252, update-desk/crates/ud-root/src/units/layout.rs:256.
>
>    The live path does not run `Layout::precondition()`. `Disk::sub()` follows directory symlinks, while the new exemption derives parent and target paths lexically.
>
>    **Failure scenario:** after the package step, `initrd.target.wants` points to a directory outside the vendor tree. That directory contains a root-owned `systemd-battery-check.service` link reading `../systemd-battery-check.service`. The vendor parent/target files and dpkg records remain unchanged. The exemption succeeds, although the inspected link is outside the vendor tree and its relative target resolves elsewhere. Previously this dependency was refused.
>
>    **Suggested fix:** make installed-link attribution enforce its structural prerequisites in every caller: require a real dependency directory and verify that the link actually reaches the regular vendor file being hashed. Add a live-check regression case with a redirected dependency directory. This is a persistent layout discrepancy, not merely the documented concurrent-root race.
>
> Non-blocking notes:
>
> - **Real Debian comparison:** installed systemd is `257.13-1~deb13u1`. The directives at /usr/lib/systemd/system/system-update.target:17 and /usr/lib/systemd/system/storage-target-mode.target:13 match the intended exemptions. The installed battery-check link has the exact expected relative text, and the three target files plus battery-check file match their recorded md5sums. The change removes those identified blockers by inspection; a complete real-package plan was not executed.
> - The list additions are exactly the three requested names. The existing health-unit, dependency and `service` checks consume those lists; I found no additional regression in those uses within this diff. D2c’s separate effect-closure review remains untouched.
> - The candidate’s same-archive constraint is sound: validation permits one archive per package, and the helper requires both payloads from `systemd`. Installed hashes and candidate payloads are evaluated separately. The new fixture uses different version strings but identical payloads; differing payloads would strengthen coverage.
> - DESIGN/PLAN appropriately identify attribution choices and retain VM validation for real systemd, installed-only trigger rounds, libc6-trigger processing and live verification. Their ownership/layout assurances need the fixes above. The new tests omit those three failure scenarios. No newly introduced private operational material was found.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

All three findings are accepted and fixed. The decision-44 text in DESIGN
14.4 and the *Review P182* entry under PLAN Task 27's decision-44 box
record each change.

| Finding | Response | Where |
|---|---|---|
| P182-C1 diversion handling does not establish ownership of the installed link | The file list now keeps both ends of a diversion. The installed and candidate proofs exclude every diverted path, the supporting parent and target files included. The diversion database also covers a new candidate path that is absent from the installed lists. Tests cover diversion annotations in the installed, live and candidate checks, a diverted new path, and malformed diversion evidence. | `ud-root/src/units/dpkg.rs`, `ud-root/src/units/check.rs`, tests |
| P182-C2 candidate ownership proof ignores statoverrides | A statoverride is matched on the complete path, merged-`/usr` spellings included. Any override of the link, the parent or the target refuses the exemption before planning. A test covers a pending override whose current metadata still looks acceptable. | `ud-root/src/units/layout.rs`, `ud-root/src/units/check.rs`, tests |
| P182-C3 the live exemption can follow a redirected dependency directory | Every caller of the link attribution now requires a real dependency directory, not a symlink. It checks that the link resolves to the regular vendor file being hashed, in the live check too. A test redirects `initrd.target.wants` after the package step. | `ud-root/src/units/check.rs`, tests |
| Notes (the real Debian 13 comparison, the list additions, same-archive proof, differing payloads) | A fixture with differing installed and candidate payloads was added; otherwise no change. | tests |

### Notes

- **Designer's calls:** bounded, fail-closed parsing of the diversion database; every relevant statoverride refuses, even one that would be safe. No dependency was added.
- **Changed test expectations:** none; seven root-ns tests and two unit tests were added.
- **Residuals:** concurrent root changes remain outside the atomic guarantees, as before.
- **VM stage** gains a real `systemd` unpack with these files, and the live check after it.

### Verification

The writing session ran fmt, both clippy runs, the release build with its hook scan and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1829 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 267 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
