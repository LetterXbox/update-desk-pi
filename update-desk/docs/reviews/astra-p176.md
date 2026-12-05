# GPT-6 Astra review P176: Task 27 Part D2a, fixes for review P175

- **Review:** GPT-6 Astra, round P176 (2026-11-03), in its own worktree,
  of `git diff 7b193ea..ac5c1fe`: the fixes for review P175 of PLAN M8
  Task 27 Part D2a. The probe now checks its files by inode before every
  rename. Its cleanup keeps and reports a foreign occupant instead of
  succeeding. A stopped restore's cleanup stays best effort and logs any
  copy it could not remove. The wrapper applies `path_refusal` before
  skipping covered paths. Part D2b, Part E, Tasks 27b and 28 and the open
  owner question on systemd 257's own targets were out of scope. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **accepted**, with one low, non-blocking finding
  (P176-C1) and non-blocking notes. P175-C1 and C2, and so P174-C3,
  were found closed. This closes Task 27 Part D2a. No private
  operational material was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`ac5c1fe`.

---

## Part 1 — Review text (P176)

> **ACCEPTED** for Part D2a.
>
> P175-C1 and P175-C2, and therefore P174-C3, are closed by source inspection of `git diff 7b193ea..ac5c1fe`. No blocking findings remain.
>
> 1. **P176-C1 — Low, non-blocking — `unbuild` overstates the result of a cleanup failure.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:2075, update-desk/crates/ud-root/src/paths.rs:2081, update-desk/crates/ud-root/src/paths.rs:1487, update-desk/crates/ud-root/src/paths.rs:1529; update-desk/docs/DESIGN.md:8104.
>
>    **Scenario:** A restore stops while building its copy. `unbuild` successfully deletes that copy, but retirement’s subsequent parent sync fails. The new log says the copy “was not removed” and “the next request refuses it.” In fact, the next survey can observe the absent name, sync its parent, clear the retiring record and proceed.
>
>    **Suggested fix:** Report that cleanup did not complete and residue *may* remain. Qualify the documentation: a present retiring entry refuses; an absent entry is reconciled. The original refusal and safe recovery behavior are preserved, so this is a diagnostic issue.
>
> Non-blocking notes:
>
> - **Probe transitions and ownership:** Both identities are checked before exchange; afterward `-b` is checked for A, then `-a` for B immediately before moving it; `-c` is checked afterward. Held descriptors prevent inode reuse during cleanup. I found no remaining route that moves or removes a foreign inode outside the documented root-only check-to-syscall window. References: update-desk/crates/ud-root/src/paths.rs:890, update-desk/crates/ud-root/src/paths.rs:928, update-desk/crates/ud-root/src/paths.rs:940, update-desk/crates/ud-root/src/paths.rs:960.
>
> - **Cleanup and precedence:** Exclusive-create `EEXIST` becomes named `staging_entry`. Cleanup distinguishes absence from foreign occupancy, preserves strangers, and reports them. A step’s foreign result precedes cleanup’s first stranger; foreign occupancy outranks unsupported operation, which outranks I/O failure and success. Unsupported operation remains logged when outranked. Displaced files outside the probe’s three names are correctly left alone. References: update-desk/crates/ud-root/src/paths.rs:902, update-desk/crates/ud-root/src/paths.rs:965, update-desk/crates/ud-root/src/paths.rs:974.
>
> - **Path refusal and recovery:** Moving `path_refusal` before the covered-path skip correctly rejects protected descendants without replacing earlier backup evidence. It does not change D1’s package contract. Owner staging-entry cleanup now holds the backup lock through inspection, removal and sync. References: update-desk/crates/ud-root/src/paths.rs:1161; update-desk/crates/ud-root/src/backup.rs:1029; update-desk/docs/DESIGN.md:8133.
>
> - **Tests and hooks:** The revised tests cover both exchanged-name replacements, exclusive-create collisions, cleanup replacements, unsupported-operation precedence, covered refused paths, removal byte/depth limits and stopped-copy residue. New hook calls and their module remain feature gated. Additional multiple-stranger and cleanup-I/O combinations would strengthen precedence coverage. Reported test counts and release-binary exclusion were not independently verified.
>
> - **Earlier closures and remaining validation:** I found no regression in copy durability ordering, retirement, journal reconciliation, repeated discard verification, bounded traversal or D1 behavior. DESIGN retains the necessary VM checks for separate-filesystem power loss, probe residue, retirement retries, ownership, ACLs, capabilities and security labels. Except for P176-C1’s reporting qualification, the scoped documentation agrees with the implementation.
>
> - No private operational material was found in the scoped diff. Excluded decisions, accepted designs and the systemd question were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

The acceptance is recorded, and the one low finding is fixed. The systemd
257 rule is unchanged and still awaits the owner.

| Finding or note | Response | Where |
|---|---|---|
| P176-C1 `unbuild` overstates the result of a cleanup failure | The log line now says the stopped restore's cleanup of its copy did not complete, that a copy left there is refused by the next request, and that an absent one is reconciled. DESIGN and `unbuild`'s doc comment say the same: the survey refuses a present retiring copy (`staging_entry`) and reconciles an absent one, for example a copy removed before its parent's sync failed. The request keeps its own refusal, as before. The test `a_stopped_copy_left_by_its_bound_is_refused_next` matches the new wording. | `ud-root/src/paths.rs`, `docs/DESIGN.md`, tests |
| Probe transitions, cleanup and precedence | No change. | — |
| Path refusal and recovery | No change. | — |
| Tests and hooks: more precedence combinations | Carried to Part D2b's first change as tests: several strangers at once, and a stranger together with a cleanup I/O failure. | `docs/PLAN.md` |
| Earlier closures and VM checks | No change. The VM-stage items stay as listed in DESIGN: separate-filesystem power loss, probe residue, retirement retries, ownership, ACLs, capabilities and security labels. | — |

### Notes

- Task 27 Part D2a is closed. Part D2b (npm-global; compose status, pull
  and up with the backup image tag; `service` with the reboot-effect
  check; the acquisition verbs; fixed executables; per-kind signer
  limits) comes next.
- PLAN Task 27 gains a P176 note.

### Verification

On the build host, after the fix:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the changed sources;
- `cargo test --locked --workspace --no-fail-fast`: 1708 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 180 root-ns tests ran through `bwrap` and passed, none skipped.

The fix changes a log message, a doc comment, a test's expected text and DESIGN. It adds no hook, so the P175 check of the release binary stands.
