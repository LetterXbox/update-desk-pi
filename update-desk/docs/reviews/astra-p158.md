# GPT-6 Astra review P158: Task 27 Part C2a, the apt verbs

- **Review:** GPT-6 Astra, round P158 (2026-11-02), in its own worktree,
  of `git diff 09be8cd..9279c97`: new work for PLAN M8 Task 27 Part C2a,
  the wrapper's `apt-refresh`, `apt-plan` and `apt-upgrade`, wired to
  Part C1's unit check, and the desk's signer limits for them. C2b
  (`apt-install`, `apt-repair`, `apt-keep`), Parts D and E and the open
  owner question on systemd 257's own targets were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P158-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `9279c97`.

---

## Part 1 — Review text (P158)

> **CHANGES REQUIRED**
>
> 1. **P158-C1 — High: The checked archives are not bound to the install transaction.**\
>    References: update-desk/crates/ud-root/src/step.rs:133, update-desk/crates/ud-root/src/step.rs:245, update-desk/crates/ud-root/src/apt.rs:102, update-desk/crates/ud-root/src/apt.rs:291.
>
>    Simulation, download and installation independently resolve unversioned package names. Suppose simulation selects version 2, whose archive is already cached. An index refresh before download makes version 3 the candidate. Download fetches version 3, but `locate` selects the cached version 2 using the earlier effect set. Its unit check passes; installation then selects version 3 from the same cache. `--no-download` permits this because version 3 is already present.
>
>    An unchecked version—and potentially additional dependencies—can therefore install outside the signed effect set. This needs no file modification between the unit check and installation, so it falls outside C1’s acknowledged race limitation.
>
>    **Suggested fix:** Bind the actual installation transaction and its archives to the signed, checked set. For example, validate the resolved transaction and selected files at apt’s pre-dpkg boundary while its transaction locks are held, refusing any mismatch. Add a regression with the earlier candidate cached and a newer candidate downloaded.
>
> 2. **P158-C2 — High: Configure-only packages escape both the effect set and the unit check.**\
>    References: update-desk/crates/ud-root/src/apt.rs:232, update-desk/crates/ud-root/src/step.rs:138, update-desk/crates/ud-root/src/step.rs:245.
>
>    Every nonempty `Conf` line is discarded, including one without a corresponding `Inst`. If an unrelated package remains unpacked or half-configured after an earlier failed operation, apt can configure it during the requested upgrade. Its configuration script can start its service, although that package never entered the signed effect set or the pre-install unit check. A pending service with an unsafe reboot directive therefore bypasses the stated guarantee. `--no-download` does not prevent configuration of already-unpacked packages.
>
>    Skipping the ordinary `Conf` accompanying an `Inst` is reasonable; silently accepting additional configure-only work breaks the coverage and unit-check guarantees.
>
>    **Suggested fix:** Refuse upgrades containing configure-only work outside the checked set, or establish a deterministic precondition excluding pending configuration work. This can fail closed without implementing C2b’s repair verb. Add a case with a valid requested upgrade plus an unrelated pending package.
>
> 3. **P158-C3 — Medium: `Outcome::valid` accepts impossible successful “unchanged” upgrades.**\
>    References: update-desk/crates/ud-root-proto/src/reply.rs:270, update-desk/crates/ud-root-proto/src/reply.rs:287, update-desk/crates/ud-root/src/state.rs:285, update-desk/crates/ud-adapters/src/root.rs:461.
>
>    The outcome `{"verb":"apt-upgrade","complete":true}` passes validation: omitted fields default to `changed=false`, no refusal and no effect set. The step can never produce this successful outcome, yet both persisted-outcome reading and the client accept it. A malformed record or host answer can consequently supply the exact “complete and unchanged” combination the design treats as evidence that nothing installed.
>
>    **Suggested fix:** Enforce the writer’s full invariants: successful upgrades must be changed and carry a nonempty, removal-free effect set; every changed upgrade must carry that set; unchanged upgrades must have a refusal; successful plans must carry an effect set, including an explicitly empty one. Add negative tests for omitted fields and impossible combinations.
>
> Non-blocking notes:
>
> - The signer correctly withholds `apt-upgrade` pending Part D coverage and restricts refresh/plan to apt-item scope.
> - The added tests cover many refusal paths, but do not exercise interruption around the provisional outcome, cancellation during installation, or the live-check reload retry.
> - I found no private operational material in the scoped diff. The excluded owner decisions and accepted designs were not reopened.
>
> The review was read-only. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All three findings are accepted. The fix binds apt's actual transaction to
the checked files at apt's pre-dpkg boundary. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P158-C1 Checked archives not bound to the install | **Pins:** the download and the install name every installing effect-set package as `pkg=candidate`, dependencies included. A final pinned simulation of the signed set must give that set again. **Hashes:** each download is hashed before and after the unit check, and the checked set, paths and hashes go to `<id>.checked` before the install. **Hook:** the install adds `DPkg::Pre-Install-Pkgs::=<wrapper> apt-verify <id>` with protocol version 3. apt runs it with its lock held, before dpkg. The new `apt-verify` step runs only inside the request's unit, for an `apt-upgrade` in its installing stage. It accepts only one thing: each effect-set package unpacked exactly once, at its candidate and from the checked path, with the recorded SHA-256 and the installed old version. `**CONFIGURE**` is allowed only for effect-set packages, with no `**REMOVE**` or `**ERROR**`. Input below version 3, or anything unparsable, refuses as `apt_transaction_mismatch`, and apt aborts before dpkg runs. Tests: the review's case (v2 checked from the cache, v3 installed), the checked version from another path, other bytes at the checked path, a package outside the set, one left out, one unpacked twice; each is refused by the real hook, with dpkg never run. | `ud-root/src/apt.rs`, `step.rs`, new `verify.rs`, tests |
| P158-C2 Configure-only packages | Before the first simulation and again right before the install, the step refuses with `dpkg_pending_work`, naming the package, if dpkg reports any package outside installed, config-files or not-installed, or with an error flag. It reads all packages with `dpkg-query`, bounded at 64 MiB and 60 s, and also refuses on any `dpkg --audit` output. The hook refuses `**CONFIGURE**` for a package outside the set. This fails closed until C2b's `apt-repair`. Tests: the five pending states and a reinstall-required flag, `dpkg --audit` output, work that appears during the plan, and an unrelated `**CONFIGURE**` in the hook's input. | `ud-root/src/step.rs`, `verify.rs`, tests |
| P158-C3 Impossible outcomes accepted | `Outcome::valid` enforces each verb's writer invariants, on write, on reading the outcome file and in the desk client. A successful `apt-upgrade` is changed, with a non-empty, removal-free effect set, and every changed one carries that set. An unchanged one has a refusal, and a successful `apt-plan` carries an effect set, even an empty one. The review's `{"verb":"apt-upgrade","complete":true}` refuses, with 20 other impossible records in unit tests and 5 in the desk test. | `ud-root-proto/src/reply.rs`, `ud-root/src/state.rs`, `ud-adapters/src/root.rs`, tests |
| Note: interruption, cancel, live-check reload | New root-ns tests: a status during the install reads *changed* and incomplete; a cancel there reads stopped-after-start; the live check's single reload is covered both passing and still stale. | tests |

### Notes

- **Designer's calls**, recorded in DESIGN 14.4 "As built (Part C2a)":
  - **Version key spelling:** the hook's `Version` key is set under both of
    its possible spellings, and the hook refuses input below version 3
    either way.
  - **`Outcome::package`:** a new field that names the package concerned.
  - **Refusals and reruns:** the hook writes its refusal into the outcome
    directly. That refusal sticks if apt runs the hook again. A successful
    install whose hook never ran also refuses.
  - **Still *changed* after a hook refusal:** the outcome stays *changed*
    because the administrator's hooks ran first.
  - **Input cap:** the hook reads at most 16 MiB.
- **Honest limit, recorded:** the command line can only append to apt's
  hook list. Hooks from `/etc/apt/apt.conf.d` therefore run before ours,
  including `dpkg-preconfigure`, which runs packages' debconf config
  scripts. Running ours first would mean replacing the administrator's apt
  configuration, which was rejected.
- **Checked on the agent server with a simulation only:** under
  `--only-upgrade`, apt reports a pin on a package that isn't installed
  as "Skipping …" for that request. DESIGN states the reading that the
  dependency still takes the pinned candidate, to be confirmed at the VM
  stage. The hook binds the transaction either way, so the worst case is a
  refusal.
- **VM stage:** the hook protocol, the `Version` key spelling, hook order
  and real `dpkg --audit` output are exercised only through stubs here.
- PLAN Task 27 gains a P158 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1563 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 83 root-ns tests ran through `bwrap` and passed, none skipped;
- the documented release build contains `apt-step` and `apt-verify`, and
  no test-hooks marker.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
