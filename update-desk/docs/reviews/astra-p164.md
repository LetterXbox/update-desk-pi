# GPT-6 Astra review P164: Task 27 Part C2b, the execution bound

- **Review:** GPT-6 Astra, round P164 (2026-11-02), in its own worktree,
  of `git diff aa36531..fe7bb47`: the fixes for review P163 of PLAN M8
  Task 27 Part C2b, which checked packages holding an await trigger
  interest before the package step and read recipients from dpkg's
  trigger fields. Part D, Part E and the open owner question on systemd
  257's own targets were out of scope. Code read only; the reviewer did
  not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P164-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`fe7bb47`.

---

## Part 1 — Review text (P164)

> **CHANGES REQUIRED**
>
> 1. **P164-C1 — High: the execution bound omits dpkg’s implicit package disappearance.**
>
>    References: update-desk/crates/ud-root/src/interest.rs:15, update-desk/crates/ud-root/src/step.rs:803, update-desk/crates/ud-root/src/verify.rs:307, update-desk/crates/ud-root/src/step.rs:691.
>
>    **Failure scenario:** installed package B has no await interests. Checked package A declares `Replaces: B` and overwrites all B’s remaining files. Apt can plan only A’s installation, without a removal action. During unpack, dpkg makes B disappear and invokes B’s `postrm disappear`. B was neither in the effect set nor checked by `check_awaiting`. Rejecting `**REMOVE**` and passing `--no-remove` do not prevent this unpack-time operation.
>
>    Static inspection of the installed dpkg confirms the disappearance path invokes the old package’s post-removal script. The new database comparison can detect the resulting change only afterwards. Thus an unchecked maintainer script can still run, and a package can disappear without the required removal approval.
>
>    **Suggested fix:** bound unpack-time replacement/disappearance effects before execution, refusing potential unapproved disappearance. Include any permitted implicit deconfiguration scripts in the checked set. Add a synthetic complete-file-takeover regression and corresponding VM evidence. **P163-C1 is not closed as a complete execution-bound claim.**
>
> 2. **P164-C2 — High: direct dpkg calls retain an execution race after checking.**
>
>    References: update-desk/crates/ud-root/src/step.rs:707, update-desk/crates/ud-root/src/step.rs:717, update-desk/crates/ud-root/src/step.rs:885, update-desk/crates/ud-root/src/step.rs:910, update-desk/docs/DESIGN.md:6937.
>
>    **Failure scenario:** after repair’s final reads, another package-manager operation unpacks an unchecked package and releases its locks. The wrapper’s subsequent `dpkg --configure -a` configures that package. Similarly, another operation can replace a checked trigger recipient between its check and the named trigger invocation; dpkg then executes the replacement version’s script.
>
>    Re-reading immediately before spawning dpkg does not serialize checking with execution. After-the-fact comparisons cannot prevent those scripts running. DESIGN acknowledges the configure window, but the new unconditional execution-bound claim still exceeds the implementation.
>
>    **Suggested fix:** retain the dpkg frontend lock across final validation and each direct dpkg invocation, using the documented frontend protocol and `DPKG_FRONTEND_LOCKED`; revalidate pending packages, recipient versions and interests while serialized. Add race regressions. The apt-hook recheck addresses the apt transaction window, but does not close these direct-call windows.
>
> 3. **P164-C3 — Medium: the comparison rejects a legitimate activation attributed to another package.**
>
>    References: update-desk/crates/ud-root/src/step.rs:574, update-desk/crates/ud-root/src/step.rs:584, update-desk/crates/ud-root/src/step.rs:1140, update-desk/docs/DESIGN.md:6671.
>
>    **Failure scenario:** checked producer P’s maintainer script calls `dpkg-trigger --by-package=B --await demo-trigger`. Installed B is outside the checked set; consumer C holds an await interest and has been checked. The documented `--by-package` option attributes the await to B. B legitimately changes from installed to triggers-awaited and gains C in `Triggers-Awaited`, without executing B’s script.
>
>    `outside_ok` rejects both changes, returning `apt_transaction_mismatch` before the named round can process C. The test comment that becoming awaited means the package “activated something itself” is incorrect.
>
>    **Suggested fix:** accommodate attributed activations with coherent status/list checks and validation that newly awaited consumers belong to the established execution bound. Add this scenario to the comparison and namespace fixtures. P163-C2’s recipient-selection defect is fixed, but its replacement comparison needs this correction.
>
> Non-blocking notes:
>
> - Within serialized state, the await-interest reasoning covers the dependency-driven trigger path inspected, including Pre-Depends. Ordinary unpacking can introduce interests for already-checked effect-set packages. `dpkg-trigger` records activations rather than registering interests, and `interest-noawait` overrides an await activation.
> - Selecting recipients from `Triggers-Pending`, including packages at `W`, fixes the original P163-C2 omission. Comparing both trigger fields also detects pending-list changes previously invisible in status-only comparisons.
> - The stub exercises the prescribed await-consumer scenario, but `Depends` and `Pre-Depends` use the same marker-producing implementation. Forced processing is modelled only in `apt_get`; the repair tests verify checking order and post-run refusals, not forced processing inside direct configure calls. Mutual-await completion is supplied by a copied snapshot. These are wrapper tests, not independent confirmation of dpkg semantics.
> - DESIGN explicitly records the VM assumptions and cycle-detection warning. Those additions are useful; the execution-bound wording and VM cases need the corrections above.
> - I found no concrete normal-Debian-13 incompatibility in the strict interest parser, and no private operational material or additional regression in the scoped diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5)

All three findings are accepted. The common cause: three rounds running,
DESIGN claimed an unconditional bound ("every script dpkg runs has been
judged first"), and each round found one more dpkg path. DESIGN 14.4
now makes no such claim. Instead it **enumerates** every way dpkg can call
a maintainer script of a package outside the effect set during our steps,
following Debian Policy's chapter on maintainer scripts. For each way it
says how that way is bounded, and it states the residuals. The systemd
257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P164-C1 Implicit disappearance runs an unchecked `postrm disappear` | A new unpack-time check reads each candidate's `Replaces`, `Breaks` and `Conflicts` (`dpkg-deb --show`) before the package step. It runs in every plan, so the plan verbs refuse early, and again in `apt-verify` under apt's lock. Installed `${Provides}` is a new field of the status query, and versions are compared with `dpkg --compare-versions`. Three cases refuse. A `Replaces` at a matching version whose candidates cover every path of an installed package outside the set would make that package disappear; it refuses as `apt_removal`. A `Conflicts` that an installed outside package, or anything it provides, satisfies refuses as `apt_removal`. A `Breaks` likewise refuses as the new `apt_deconfigure`, since apt passes `--auto-deconfigure` and dpkg would run that package's `prerm deconfigure`. A partial takeover runs no script and passes. Top-level merged-`/usr` links read as their `/usr` paths. Tests: a complete takeover is refused and a partial one passes. A `Breaks` hit is refused, and a `Breaks` that doesn't match the installed version passes. `Conflicts`+`Replaces` and a virtual `Provides` are refused, and so are the plan verbs. | `ud-root/src/{unpack.rs, units/dpkg.rs, step.rs, verify.rs, apt.rs}`, tests |
| P164-C2 Direct dpkg calls race after checking | The wrapper now takes dpkg's frontend lock, following `frontend-api.txt`. It takes a non-blocking whole-file `fcntl` lock on `lock-frontend`, then on `lock`, which it confirms and releases at once. dpkg is spawned with `DPKG_FRONTEND_LOCKED=1`. A held lock refuses as `apt_locked`. In a repair, the lock is held from the last pending read through the await-interest check, `dpkg --configure -a` and its whole trigger stage; it is released before `-f install`, because apt takes its own locks. Every trigger stage after a package step takes the lock itself. Its first read must match what the package step left, and the interests are checked again. Each recipient's version is revalidated under the lock. Tests: contention refuses, dpkg gets `DPKG_FRONTEND_LOCKED`, and a stub frontend that honours the lock cannot change the database inside those windows. With the locking disabled, the contention and race tests fail. | `ud-root/src/{frontend.rs, step.rs}`, tests |
| P164-C3 A `--by-package` activation attributed to an outside package is rejected | One rule now covers a package outside the run that is not a judged await-interest package. Its version, desired state and error flag stay the same. Its pending triggers may only grow. Its awaited list may grow only by judged await-interest packages, and may shrink. Its status must match the two lists (`i`, `t` or `W`), and a package in any other state must not change. So `dpkg-trigger --by-package=B --await` moving B from `i` to `W` passes. The test comment is corrected, and the case has a unit test and a namespace fixture. | `ud-root/src/step.rs`, tests |
| Note: stub fidelity | Agreed. The stub tests check the wrapper, not dpkg's semantics. Those are VM-stage items (below). | — |

### Notes

- **The enumeration** (DESIGN 14.4, *What dpkg can run, and how each is
  bounded*):
  1. `postinst triggered`: the await-interest check before the run and
     the named rounds under our lock.
  2. `postrm disappear`: the takeover check.
  3. `prerm deconfigure` and the later configure: refused on `Breaks`;
     the hook allows `**CONFIGURE**` only for the set.
  4. `prerm`/`postrm remove` through an implicit removal for
     `Conflicts`: refused on `Conflicts`. A removal apt plans is refused
     by the simulation, `--no-remove` and the hook.
  5. `postinst configure` of an outside package: the hook, for apt's step;
     the pending set read under our lock, for `--configure -a`.
  6. The old versions' scripts of the set's packages: judged at the
     installed version.
  7. The error-unwind `abort-*` paths: they reach only the set, its old
     versions, or packages already refused by 3 and 4.
  8. debconf `config` scripts: the set's own.
- **Residuals, stated in DESIGN:**
  - Between apt releasing its lock at the end of the package step and the
    trigger stage taking ours, a reinstall of a judged package at the same
    version is invisible.
  - The comparisons after each run detect; they do not prevent.
  - A root process that ignores the lock protocol is outside every bound.
  - Whether a package disappears is decided by our reading of dpkg's
    test, and host `force-*` options in `dpkg.cfg` are not read.
  - An installed package's own `Breaks` or `Conflicts` naming a candidate
    is not read; only apt's resolver bounds it.
- **Designer's calls:**
  - `nix`, already the workspace's, is added to `ud-root` for the
    `fcntl` locks, since the workspace forbids `unsafe` code;
  - the database lock is released at once rather than held until each
    dpkg run;
  - `dpkg --compare-versions` instead of a reimplementation of Debian
    version ordering;
  - architecture qualifiers are ignored, and a provided name matches
    whatever its version;
  - a path that is missing, a directory or an alias does not save a
    package from disappearing, so the check errs towards refusing;
  - bounds: 1 MiB of relation fields per candidate, 64 MiB of path names,
    60 s per query;
  - a lock file must be a root-owned regular file;
  - the separate refusal code `apt_deconfigure`, because deconfiguring
    is not removing, and the owner's evidence should say which would have
    happened.
- **VM stage, added:**
  - disappearance and `postrm disappear`, including directories,
    diversions and Multi-Arch siblings;
  - apt's `--auto-deconfigure` and `prerm deconfigure`;
  - `Conflicts`+`Replaces` implicit removal and the reverse relations;
  - the relation output of `dpkg-deb --show`, and `${Provides}` across a
    real database (one `Provides` outside the grammar would refuse every
    apt verb);
  - `dpkg --compare-versions`;
  - the frontend lock with `DPKG_FRONTEND_LOCKED`;
  - `--by-package` attribution.
- PLAN Task 27 gains a P164 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean
  (run after the last code change), and also clean for `ud-root` without
  the test hooks;
- `cargo test --locked --workspace --no-fail-fast`: 1618 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 120 root-ns tests ran through `bwrap` and passed, none skipped;
- with the locking disabled, the contention and race tests fail;
- the release build of `ud-root` contains none of the test-hook strings.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
