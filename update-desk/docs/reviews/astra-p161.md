# GPT-6 Astra review P161: Task 27 Part C2b, the apt verbs

- **Review:** GPT-6 Astra, round P161 (2026-11-02), in its own worktree,
  of `git diff 34e1869..b305b87`: new work for PLAN M8 Task 27 Part C2b,
  the wrapper's `apt-install`, `apt-repair` and `apt-keep`, the plan
  verbs `apt-plan-install` and `apt-plan-repair`, and the desk's signer
  limits for them. Part D, Part E, scheduled checks signing `apt-keep` and
  the open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with three findings (P161-C1 to C3)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `b305b87`.

---

## Part 1 — Review text (P161)

> **CHANGES REQUIRED**
>
> 1. **P161-C1 — High: repair can process an unchecked trigger recipient without detecting it.**\
>    References: update-desk/crates/ud-root/src/step.rs:300, update-desk/crates/ud-root/src/step.rs:548, update-desk/crates/ud-root/src/step.rs:556.
>
>    Consider pending package `demo-producer`, whose ordinary configuration script activates a trigger belonging to installed package `demo-consumer`. The consumer was `ii` when the pending set was read, so its units were not checked. `dpkg --configure -a` can process that newly activated trigger during the same invocation, running the consumer’s postinst. If it succeeds, the consumer returns to `ii` at the same version: the database comparison detects nothing, and repair can report success.
>
>    This requires neither concurrent root activity nor a hostile package. It exceeds the documented lock-window limitation and breaks the guarantee that packages processed by repair were unit-checked.
>
>    **Suggested fix:** prevent automatic processing of newly activated, unchecked trigger recipients; explicitly check and authorize recipients before processing them, or refuse when that cannot be established. Add a regression covering an initially installed recipient that finishes with unchanged version/status.
>
> 2. **P161-C2 — Medium: store accounting diverges from the files actually present.**\
>    References: update-desk/crates/ud-root/src/store.rs:324, update-desk/crates/ud-root/src/store.rs:339, update-desk/crates/ud-root/src/store.rs:344.
>
>    Two failure paths expose this:
>    - A corrupted saved archive fails its hash check and is downloaded again. If the correct download replaces the same hash-named destination, the capacity check nevertheless charges its entire size again. Near the limit, this returns `no_room` although replacement would add no bytes.
>    - If rename succeeds but the following directory sync fails, the new archive remains present while `total` stays unchanged. Processing subsequent packages can then exceed the 2 GiB limit.
>
>    **Suggested fix:** account for the destination’s existing size when calculating replacement growth, and reconcile accounting after any failure following rename before continuing. Add replacement-at-capacity and post-rename failure tests.
>
> 3. **P161-C3 — Medium: contradictory duplicate keep results pass outcome validation.**\
>    References: update-desk/crates/ud-root-proto/src/reply.rs:440, update-desk/crates/ud-root-proto/src/reply.rs:787, update-desk/crates/ud-adapters/src/root.rs:528.
>
>    `Outcome::valid` validates each result separately but permits duplicate package/version entries. The new “valid” fixture actually contains both `saved` and `no_room` for the same package/version. Such an outcome cannot be produced by a valid completed request, because duplicate arguments are rejected, yet the desk accepts it. This breaks the stated one-result-per-package invariant.
>
>    **Suggested fix:** reject duplicate package/version results, change the positive fixture to distinct packages, and test that contradictory duplicates are rejected by both protocol validation and the desk client.
>
> Non-blocking notes:
>
> - update-desk/docs/PLAN.md:4277 says the plan verbs were not added to the verb table; update-desk/docs/DESIGN.md:5721 now includes them.
> - The signer’s run restrictions and `AwaitsCoverage` refusals appear consistent with the stated scope. I found no private operational material in the diff.
> - The new tests cover the principal happy paths and several refusals, but do not cover the failure scenarios above.
>
> The review was read-only. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

All three findings are accepted. P161-C1 is answered as an overclaim in the
design text, with the code unchanged; C2 and C3 are fixed in code. The
systemd 257 rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P161-C1 Unchecked trigger recipient during repair | The scenario is correct. It is not new to C2b: C2a, accepted at P160, already let dpkg's trigger processing run installed packages' scripts, but said so ambiguously ("installed and, for the effect set, checked"). C2b's repair text then read as if every package dpkg processed was checked. The fix states the rule once. **Designer's call** (DESIGN 14.4 *As built (Part C2a)*, "Trigger processing of installed packages", for every apt verb that runs dpkg): dpkg's trigger processing and apt's `ConfigurePending` may run the maintainer scripts of installed packages whose files the transaction does not change, and their units are not unit-checked. Those files were on disk before the run, and any existing timer, socket or earlier apt operation could start them just the same. The check's scope is the files an apt change brings in. The review's `demo-producer`/`demo-consumer` case is the example. **What still holds:** no new or changed unit file escapes the check, and the live check runs on every unit the unit check judged. The repair's database comparison is now described as what it detects: a package outside the pending set whose recorded version or state changed. | `docs/DESIGN.md` |
| P161-C2 Store accounting | A file replacing one already at its name is charged only the size difference. After any failure once the sidecar is written, the store is listed again; if it can't be listed, the count becomes the limit (**designer's call**). Tests: a corrupt copy replaced at capacity is saved; after a failure following the rename (a `test-hooks`-only fault hook), the next package at the limit gets `no_room`. Both fail on the previous code. | `ud-root/src/store.rs`, `hooks.rs`, tests |
| P161-C3 Duplicate keep results | `Outcome::valid` refuses the same package and version twice in `kept`, and the positive fixture now uses two packages. `pending` and effect sets already refused duplicates through strict sorting. Negative tests cover all three in the protocol crate, and `kept` in the desk client. | `ud-root-proto/src/reply.rs`, `ud-adapters/src/root.rs`, tests |
| Note: PLAN and the verb table | The PLAN note now records the plan-verbs row added to the 14.4 table in `b305b87`. | `docs/PLAN.md` |

### Notes

- **Considered for P161-C1, but not built:** a stricter mechanism, recorded
  under the allowance:
  1. run `dpkg --configure --no-triggers` on the named pending set;
  2. read dpkg's state again;
  3. unit-check every package now awaiting or with pending triggers, at
     its installed version;
  4. run `dpkg --configure --pending` in bounded rounds.

  All of it would need the VM stage. Checking every package with any
  trigger interest was rejected: it includes `systemd`, so every repair on
  Debian 13 would be refused while the systemd 257 question is open.
- The trigger allowance joins the designer's calls awaiting the owner's
  confirmation.
- PLAN Task 27 gains a P161 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1583 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 97 root-ns tests ran through `bwrap` and passed, none skipped;
- the documented release build contains no test-hooks marker and no fault
  hook.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
