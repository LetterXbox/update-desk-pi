# GPT-6 Astra review P165: Task 27 Part C2b, disappearance

- **Review:** GPT-6 Astra, round P165 (2026-11-02), in its own worktree,
  of `git diff fe7bb47..edad6fd`: the fixes for review P164 of PLAN M8
  Task 27 Part C2b, which enumerated how dpkg can run an outside
  package's script, checked the candidates' `Replaces`, `Breaks` and
  `Conflicts` before the package step, took dpkg's frontend lock for
  direct dpkg calls and admitted attributed trigger activations. Part D,
  Part E and the open owner question on systemd 257's own targets were
  out of scope. Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **changes required**, with three findings (P165-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`edad6fd`.

---

## Part 1 — Review text (P165)

> **CHANGES REQUIRED**
>
> 1. **P165-C1 — High: disappearance is incorrectly gated on a candidate’s `Replaces`.**
>
>    References: update-desk/crates/ud-root/src/unpack.rs:285, update-desk/crates/ud-root/src/unpack.rs:293, update-desk/crates/ud-root/src/unpack.rs:249, update-desk/docs/DESIGN.md:6841, update-desk/docs/DESIGN.md:6903.
>
>    **Failure scenario:** installed package B owns only directories, has a `postrm`, and has no reverse dependencies preventing disappearance. Candidate A ships those directories without declaring `Replaces: B`. Sharing directories requires no replacement relation. The guard returns without examining B, but dpkg’s unpack-time disappearance scan can find that none of B’s paths saves it, invoke `B.postrm disappear`, and remove B.
>
>    Static inspection of the installed dpkg 1.22.22 confirms that this scan is not gated on `Replaces`. DESIGN’s statement that directory-only lists are left alone is therefore too broad.
>
>    The documented `force-overwrite` residual provides another concrete bypass: A overwrites all B’s files without `Replaces`, the guard skips B, and dpkg makes B disappear. This is a removal performed by the wrapper’s transaction; merely documenting it does not satisfy the new-approval requirement.
>
>    **Suggested fix:** derive disappearance candidates from dpkg’s actual ownership/disappearance conditions, rather than only replacement relations. Account for shared paths and directories, and reject or neutralize force settings that invalidate the bound. Add directory-only and forced-overwrite cases to wrapper regressions and VM validation. **P164-C1 remains open.**
>
> 2. **P165-C2 — High: effect-set membership exempts packages from the removal guard.**
>
>    References: update-desk/crates/ud-root/src/unpack.rs:265, update-desk/crates/ud-root/src/unpack.rs:269, update-desk/crates/ud-root/src/step.rs:660, update-desk/docs/REQUIREMENTS.md:216.
>
>    **Failure scenario:** a transaction upgrades B and installs or upgrades A. A declares `Replaces: B` and takes over every remaining file of B. Both packages belong to the effect set, so B is excluded from disappearance checking. When A is unpacked, dpkg can invoke B’s `postrm disappear` and remove it. Unpacking B’s candidate first can make that candidate disappear; scheduling B afterwards does not prevent the intervening removal.
>
>    Checking B’s units authorizes neither disappearance nor removal. Apt’s simulation and hook can contain only unpack/configure actions, and the post-run database comparison also skips effect-set packages.
>
>    **Suggested fix:** enforce the removal prohibition for effect-set members as well as outside packages. Consider the installed and candidate file lists and possible unpack order, distinguishing ordinary same-package upgrades from another package making it disappear. Add a two-candidate takeover regression.
>
> 3. **P165-C3 — Medium: attributed activations still fail for consumers introduced by the transaction.**
>
>    References: update-desk/crates/ud-root/src/step.rs:638, update-desk/crates/ud-root/src/step.rs:717, update-desk/crates/ud-root/src/step.rs:813, update-desk/crates/ud-root/src/step.rs:875, update-desk/crates/ud-root/tests/root_ns.rs:6581.
>
>    **Failure scenario:** the checked effect set installs consumer C with an await interest. C is configured before producer P, which depends on it. P’s `postinst` runs `dpkg-trigger --by-package=B --await demo-trigger`, attributing activation to an installed outside package B. C becomes triggers-pending and B legitimately awaits C.
>
>    C was judged as a candidate, but was absent from the pre-run interest database. Consequently, it belongs to `Judged.seen` but not `Judged.awaiting`. `outside_ok` rejects B’s new awaited entry, stopping before the named trigger round. The added fixture covers only a consumer whose interest already existed.
>
>    **Suggested fix:** admit newly awaited consumers whose current version and await interest are validated within the established checked set, including candidates that introduce interests. Add new-install and newly introduced-interest regressions. **P164-C3 is only partially closed.**
>
> Non-blocking notes:
>
> - **P164-C2 is closed for cooperating frontends.** The whole-file `F_SETLK` locks, frontend-before-database ordering, contention mapping, descriptor lifetime, and `DPKG_FRONTEND_LOCKED` handling are consistent with the documented protocol. Error returns release acquired descriptors. Repair holds the lock across final reads, configure and triggers; subsequent trigger stages also hold it throughout. Releasing the database lock early has the explicitly documented non-cooperating-writer limitation.
> - The relation parser and matching are conservative. Version comparison delegates to dpkg; ignored architecture qualifiers and provided versions broaden refusals. I found no concrete normal-Debian-13 parsing incompatibility.
> - Apart from the disappearance defects above, I found no additional unbounded maintainer-script path in the enumeration. The stated file-replacement and external-root limitations do not close the removal defects.
> - The stubs test wrapper decisions and real record-lock contention, but do not independently establish dpkg disappearance, deconfiguration, version ordering or trigger semantics. The documented VM work remains necessary and should include the scenarios above. Reported test totals were not independently verified.
> - No additional regression from the `nix` dependency or private operational material was found in the scoped diff. Debian Policy’s chapter was not installed locally; the assessment used its maintainer-script call taxonomy, installed dpkg documentation and static executable inspection.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

All three findings are accepted. The systemd 257 rule is unchanged and
still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P165-C1 Disappearance gated on `Replaces` | The check no longer reads `Replaces`. It follows dpkg's own disappearance scan and decides by path coverage alone. For each candidate A, it checks every list of every package B with a different name: B's installed list, and B's candidate list when B is in the set. A list counts if it is non-empty once `/.` is dropped. If every path in it is either shipped by A or listed by a package other than A and B, the check refuses as `apt_removal`, naming B. That second condition matches dpkg's reading that a path shared with a third package, usually a directory, does not save a package. Top-level merged-`/usr` links count as their `/usr` paths. Coverage does not depend on whether an overwrite was allowed, so the force-overwrite residual and the "directory-only lists are left alone" text are gone. Every installed list is read in one `dpkg-query -L` call, bounded at 128 MiB and 120 s. The status query gains `${binary:Package}`. Tests: a directory-only package without `Replaces` is refused, and so are a forced takeover without `Replaces` and a merged-`/usr` takeover. A partial overlap passes. An upgrade covering its own list passes. The plan verbs refuse, and so does the hook under apt's lock. Unit tests check that ordinary transactions pass: a package upgraded alone, a transitional package shipping only `/usr/share/doc/<name>`, and two library versions sharing only directories. | `ud-root/src/{unpack.rs, units/dpkg.rs, apt.rs}`, tests |
| P165-C2 Effect-set members exempt from the removal guard | The scan covers set members too, in both unpack orders: their installed list and their candidate list are each checked against every other candidate. Test: a two-candidate takeover in which B is in the set refuses in both orders. | `ud-root/src/unpack.rs`, tests |
| P165-C3 Attributed awaits on consumers the transaction brings | After every dpkg run, the interests are read again first. Every package with an await interest must still be at a judged version, and candidate versions count as judged. An outside package's awaited list may then grow only by packages in that set. So a consumer the transaction newly installs, or upgrades so that it gains an await interest, is admitted. Tests, in unit tests and namespace fixtures: a newly installed consumer passes, and an upgraded consumer gaining an interest passes. A consumer with a noawait interest is refused, and so is an await on a package that is neither installed nor judged. With the check given the pre-run set instead, the new test fails. | `ud-root/src/{step.rs, interest.rs}`, tests |
| Notes: the lock, parsing, the enumeration, stub fidelity | No change needed. The VM-stage list now includes the scenarios this review named. | DESIGN 14.4 |

### Notes

- **Designer's calls:**
  - dpkg's exceptions to disappearance are ignored, except that a
    package never counts against its own name's lists. The ignored
    exceptions are a dependent installed package, a diverted path and a
    Multi-Arch: same sibling. Ignoring them can only make the check
    refuse more.
  - nothing is read from disk for the scan; dpkg's lists and the
    archives decide;
  - its bounds are 128 MiB and 120 s. Over the bound refuses as
    `unit_check_limit`, and a failed query as `package_query_failed`.
- **Cost:** every plan and the hook read every candidate archive a
  second time, plus every installed file list. No existing fixture
  tripped the new check. On a Debian 13 host of about 900 packages, no
  package has all its paths listed by other packages.
- **VM stage, added:**
  - the scan's exact condition: directories, `/.`, a path shared with a
    third package, reverse-dependency protection, diversions and
    Multi-Arch;
  - the directory-only, forced-overwrite and two-candidate (both orders)
    scenarios;
  - attribution to a newly installed consumer;
  - the `dpkg-query -L` output for many packages.
- PLAN Task 27 gains a P165 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean
  (run after the last code change), and also clean for `ud-root` without
  the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1625 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 123 root-ns tests ran through `bwrap` and passed, none skipped;
- the release build of `ud-root` contains none of the test-hook strings.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
