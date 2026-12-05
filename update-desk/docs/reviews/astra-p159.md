# GPT-6 Astra review P159: Task 27 Part C2a, the apt verbs

- **Review:** GPT-6 Astra, round P159 (2026-11-02), in its own worktree,
  of `git diff 9279c97..38af7b7`: the fixes for review P158 of PLAN M8
  Task 27 Part C2a. These are the pins, the checked-file hashes, the
  protocol-3 `apt-verify` hook, the pending-work precondition and the
  outcome invariants. C2b, Parts D and E, the VM-stage confirmations and
  the open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P159-C1) and
  non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`38af7b7`.

---

## Part 1 — Review text (P159)

> **CHANGES REQUIRED**
>
> 1. **P159-C1 — High: The pending-work precondition is checked before apt acquires its transaction lock.**
>
>    References: update-desk/crates/ud-root/src/step.rs:330, update-desk/crates/ud-root/src/step.rs:350, update-desk/crates/ud-root/src/verify.rs:390, update-desk/docs/DESIGN.md:6502.
>
>    After the final `pending()` succeeds, the wrapper writes and syncs two records before starting apt. Another package transaction can finish in that interval and leave an unrelated package triggers-pending—for example, an operation using `--no-triggers`.
>
>    The hook validates its explicit package actions but never rechecks pending work. Pending-trigger processing through dpkg’s blanket pending operations is not necessarily represented by an individual `**CONFIGURE**` action. Consequently, the hook can accept the checked transaction while dpkg subsequently runs the unrelated package’s pending maintainer script. This is pre-existing work from another transaction, outside the documented allowance for triggers activated by the checked packages.
>
>    **Suggested fix:** Revalidate the pending-work precondition inside `apt-verify`, while apt holds its transaction locks and before accepting the transaction. Persist any refusal and preserve the conservative `changed` outcome. Add a regression that introduces unrelated pending work after the second preflight check but before the hook; the current test injects it during download, before that check (update-desk/crates/ud-root/tests/root_ns.rs:4506).
>
> Non-blocking notes:
>
> - **P158-C1 is closed:** pins, checked-file hashes and the hook bind explicit unpack operations to the checked set.
> - **P158-C2 remains incomplete** because of P159-C1. Existing pending states and explicit foreign configuration actions are otherwise refused.
> - **P158-C3 is closed:** validation rejects the reported impossible outcomes on write, read and client acceptance.
> - The hook’s entry gate checks unit membership, request phase, verb, cancellation, step claim and provisional records. A sequential retry after refusal remains blocked by the completed refusal outcome.
> - The added tests cover archive substitution, transaction mismatches, pending states, outcome validation and reload retries. Repeated-hook refusal and actual deadline/crash termination still lack direct coverage; the cancellation stub allows the step to continue afterward.
> - I found no additional regressions to Parts B or C1, or private operational material in the scoped diff. The excluded decisions and deferred VM checks were not treated as findings.
>
> The review was read-only. No files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The finding is accepted. The systemd 257 rule is unchanged and still awaits
the owner.

| Finding | Response | Where |
|---|---|---|
| P159-C1 Pending-work check before apt's lock | After the hook accepts the transaction's actions, it runs the same pending-work check (`dpkg-query` over all packages plus `dpkg --audit`, with the same bounds). This happens while apt holds its locks and before any dpkg run of this transaction, so the state read is still the state before the transaction. A refusal is `dpkg_pending_work` naming the package. It is sticky like the hook's other refusals, and the outcome stays *changed*. The two earlier checks stay, so `apt-upgrade` checks three times. The hook also verifies the ownership of `dpkg-query` and `dpkg` itself, since it runs them outside the step. Tests: the stub's `apt-get install` makes an unrelated package triggers-pending just before it runs the hook, and the hook refuses with dpkg never run; a second case does the same with `dpkg --audit` output. | `ud-root/src/verify.rs`, `apt.rs`, tests |
| Note: repeated hook after refusal | A test runs the hook again after a refusal, on the checked transaction; it is refused again, for the standing reason. The test exposed that a second run was refused by the gate's stage check (`bad_state`) instead. **Designer's call:** the gate now also admits a request whose hook already refused, so the standing refusal answers. | `ud-root/src/verify.rs`, tests |
| Note: deadline or crash during the install | A test has the stub manager kill the step with SIGKILL while dpkg is running. The request reads *ended* with result `timeout`/`killed`/`KILL`, and the outcome is *changed* and incomplete. A later `cancel` changes nothing. | tests |

### Notes

- **For the VM stage:** read-only `dpkg-query` and `dpkg --audit`
  working while apt holds dpkg's frontend lock is our reading of dpkg.
  DESIGN states it that way, alongside the other VM-stage confirmations.
- DESIGN 14.4 "As built (Part C2a)" describes the three checks, the last
  under apt's lock. PLAN Task 27 gains a P159 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1566 passed, 0 failed,
  13 ignored (the existing environment-gated tests);
- all 86 root-ns tests ran through `bwrap` and passed, none skipped;
- the documented release build contains `apt-step` and `apt-verify`, and
  no test-hooks marker.

A search of the changed files found no private host names, addresses,
account names, thread ids or local paths.
