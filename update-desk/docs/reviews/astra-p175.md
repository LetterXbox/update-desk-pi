# GPT-6 Astra review P175: Task 27 Part D2a, fixes for review P174

- **Review:** GPT-6 Astra, round P175 (2026-11-03), in its own worktree,
  of `git diff 8f86e23..7b193ea`: the fixes for review P174 of PLAN M8
  Task 27 Part D2a. They sync each copy and its parent before its inode
  is recorded, give a whole removal one bound (`removal_limit`), make
  the probe hold its files open and work by inode, reserve `.ud-probe-`
  in every path component, and run the owner's recovery under the
  backup lock. Part D2b, Part E, Tasks 27b and 28 and the open owner
  question on systemd 257's own targets were out of scope. Code read
  only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings (P175-C1 and C2),
  both in the probe, and non-blocking notes. P174-C1 and C5 closed;
  C2's and C4's defects were found fixed, with qualifications; P174-C3
  stayed open as P175-C1 and C2. No private operational material was
  found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`7b193ea`.

---

## Part 1 — Review text (P175)

> **CHANGES REQUIRED**
>
> P174-C1 and C5 are closed by source inspection. C2’s aggregate-allocation defect and C4’s probe-name collision defect are fixed, with qualifications below. P174-C3 remains open.
>
> 1. **P175-C1 — Medium — The probe moves foreign entries before checking ownership.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:907, update-desk/crates/ud-root/src/paths.rs:911, update-desk/crates/ud-root/src/paths.rs:918; update-desk/crates/ud-root/tests/root_ns.rs:10064, update-desk/crates/ud-root/tests/root_ns.rs:10073; update-desk/docs/DESIGN.md:7967.
>
>    After creating its files, the probe performs `RENAME_EXCHANGE` without checking that both names still identify those files. If another root process replaces `-a` with a directory, the probe moves that directory to `-b`, detects the mismatch afterward, and removes its own file now occupying `-a`. The new test explicitly expects this behavior.
>
>    This changes an unrelated entry’s pathname and contradicts DESIGN’s promise that unknown occupants are never moved. It exceeds the documented check-to-unlink residual: there is no ownership check before this exchange.
>
>    **Suggested fix:** Check both source identities immediately before the exchange, retain the post-exchange checks, and check the source immediately before the subsequent rename. Change the replacement test to require the stranger to remain at its original name; cover replacement of `-b` too. Document the remaining root-only check-to-rename race accurately.
>
> 2. **P175-C2 — Medium — Cleanup can observe a foreign probe occupant and still report success.**
>
>    References: update-desk/crates/ud-root/src/paths.rs:876, update-desk/crates/ud-root/src/paths.rs:926, update-desk/crates/ud-root/src/paths.rs:932, update-desk/crates/ud-root/src/paths.rs:944; update-desk/docs/DESIGN.md:7966.
>
>    Suppose the exchange and move succeed, then another root process replaces `-b` before cleanup examines it. Cleanup sees an inode outside `ours`, takes `Ok(_) => {}`, and leaves `cleaned` true. With a successful directory sync, the probe returns success despite having observed the foreign occupant. Backup can consequently succeed with known probe residue that blocks the next restore.
>
>    This is distinct from a replacement after the final ownership check: the code actually observes the mismatch and ignores it. Similarly, an occupant appearing at `-a` or `-b` between the initial scan and exclusive creation produces generic `io`, rather than the promised `staging_entry`.
>
>    **Suggested fix:** Distinguish absent names from foreign occupants during cleanup, preserve strangers, and return a named `staging_entry` when one is observed. Map exclusive-create `EEXIST` consistently. Add injections before creation and before cleanup, asserting preservation and refusal.
>
> Non-blocking notes:
>
> - **Durability:** The first `staged` write precedes creation. File/directory tops and affected parents are synced before the second write publishes inode ownership; symlink creation is covered through its parent sync. This removes the identified cross-filesystem ordering gap. References: update-desk/crates/ud-root/src/paths.rs:2049, update-desk/crates/ud-root/src/paths.rs:2062, update-desk/crates/ud-root/src/paths.rs:2078. Actual power-loss behavior remains a VM-stage check.
> - **Removal:** Descendants share one allowance, charged before descent, so nested listings no longer multiply the entry budget. A limit failure retains the durable retiring record; retry refuses a present sibling, and owner removal permits reconciliation. Direct restore/discard removal propagates `removal_limit`. Best-effort `unbuild`, however, suppresses cleanup errors and preserves the original refusal; the documentation should qualify its blanket reporting claim. References: update-desk/crates/ud-root/src/paths.rs:1448, update-desk/crates/ud-root/src/paths.rs:1808, update-desk/crates/ud-root/src/paths.rs:2033.
> - **Reserved prefix:** Newly recorded paths, manifest roots and descendants, walked entries, card backup paths and signer requests use the shared rule. One harmless acceptance discrepancy remains: the wrapper skips already-covered arguments before applying `path_refusal`, whereas the signer refuses them. This creates no new manifest path or probe collision. Reference: update-desk/crates/ud-root/src/paths.rs:1129.
> - **Owner recovery:** The uncertain-run procedure now holds the correct lock and syncs repairs before removing the record. Backup, both restore kinds, discard and backup reconciliation use that lock. Task 28’s quarantine wiring remains explicitly pending. Applying the same lock discipline to the preceding staging-entry cleanup instructions would improve clarity.
> - **Tests and hooks:** The explicit `restore-parent-sync rename` change preserves the original test’s target. New hooks remain feature gated, and limits remain clamped. Add removal byte/depth-bound and stopped-copy cleanup coverage. Reported test counts and release-binary exclusion were not independently verified.
> - **Earlier closures and residuals:** I found no regression in application-rename checks, reconciliation ordering, repeated discard verification, retirement recovery, bounded copying or D1 behavior. The documented VM checks remain necessary, including separate-filesystem power cuts, probe residue, retirement retries, ownership, ACLs, capabilities and security labels. The two probe findings exceed the documented residuals.
> - No private operational material was found in the scoped diff. Excluded decisions, accepted parts and the systemd question were not reopened.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5)

Both findings and the notes are accepted. All the changes are in the
probe, `unbuild`'s reporting, the order of the path checks, the owner's
instructions and the tests. The single-rename design and every earlier
closure are unchanged. The systemd 257 rule is unchanged and still
awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P175-C1 The probe moves foreign entries before checking ownership | The probe now checks by inode, immediately before the `RENAME_EXCHANGE`, that `-a` holds its file A and `-b` holds B. After the exchange it checks that `-b` holds A, then that `-a` holds B last, just before the `RENAME_NOREPLACE` to `-c`. The check that `-c` then holds B is kept. A stranger at `-a` or `-b` stays at its own name and is refused as `staging_entry`, naming it. `the_probe_touches_only_its_own_entries` now expects the stranger to remain at `-a`, and runs the same case for `-b`. DESIGN states the remaining check-to-rename window accurately (see Notes). | `ud-root/src/paths.rs`, `docs/DESIGN.md`, tests |
| P175-C2 Cleanup can observe a foreign probe occupant and still report success | Cleanup now tells an absent name, which needs nothing, from a foreign occupant. It keeps the occupant and reports `staging_entry` naming it, so the probe no longer returns success. An `EEXIST` on the exclusive create is now `staging_entry` for that name, not `io`. New hook points, gated under `test-hooks`: `occupy-probe-create`, after the scan and before the files are made, and `swap-probe-cleanup`, after the renames and before cleanup. New test `the_probe_reports_every_stranger` covers an occupant appearing before creation at `-a` and at `-b`; `-b` and `-c` replaced before cleanup; and a stranger outranking `restore_unsupported`. Each case checks that the stranger is preserved. | `ud-root/src/paths.rs`, `ud-root/src/hooks.rs`, tests |
| Note: `unbuild` keeps its own refusal | DESIGN no longer claims that every stopped removal is reported as `removal_limit`. `unbuild` stays best effort and keeps the request's own refusal, but now logs a line naming any copy it could not remove. The next request's survey refuses that copy as `staging_entry`. Restore steps 5 and 7 say "best effort". | `ud-root/src/paths.rs`, `docs/DESIGN.md` |
| Note: lock discipline for `staging_entry` cleanup | The owner removes a `staging_entry` occupant under `flock -n /var/lib/update-desk/backup.lock sh`, held throughout, syncing the directory before release, as *Owner recovery* already does. | `docs/DESIGN.md` |
| Note: covered arguments skip `path_refusal` | The wrapper applies `path_refusal` before skipping covered paths, so it and the signer agree. No D1 contract changes; D1 covers packages only. Test `a_refused_path_is_refused_even_when_covered`: `.ssh` and `.ud-probe-` paths beneath a covered path. | `ud-root/src/paths.rs`, tests |
| Note: removal byte/depth bounds and stopped-copy cleanup | Test `a_removal_stops_at_its_byte_and_depth_bounds`: the byte bound uses the limits hook lowered to `meta 2000`, and the depth bound a real tree 130 levels deep. Test `a_stopped_copy_left_by_its_bound_is_refused_next` uses the `restore-file-sync` fault with `entries 1`. A fault at the staged parent sync cannot trip the bound, because the copy is still an empty top directory at that point. | tests |

### Notes

- **Designer's calls:**
  - **Probe precedence:** the first foreign occupant seen outranks `restore_unsupported`, which outranks `io`, which outranks success. An occupant seen at a step counts before one seen at cleanup. The occupant is unexplained residue in the owner's directory and blocks the run's next probe anyway. The missing file-system support shows up again once the occupant is gone, and the log still notes it.
  - **Stopped restores:** a restore that stops removes its copies best effort, keeps its own refusal, and logs any copy left behind.
- **Changed test expectation:** in `the_probe_touches_only_its_own_entries`, a replaced `-a` used to be moved to `-b` by the exchange. The test now expects `staging_entry` naming `-a`, with the stranger still there. The probe's displaced file stays at the test's `<name>.swapped`, a name the probe never claims, and its other file is removed.
- **New residual:** there is a window between each inode check and the rename or unlink that follows it. Only another root process can use it, because the parent is root's alone. A rename's after-check still catches an entry swapped in this way and reports where it went; one swapped in just before a cleanup unlink is removed unseen. This replaces the earlier residual about comparing a probe name just before its unlink.
- **VM stage:** no new items. These are races between processes on one host, not file-system behaviour.
- PLAN Task 27 gains a P175 note.

### Verification

On the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean, after touching the changed sources so it re-checked `ud-root`, the only crate whose code changed;
- `ud-root`'s clippy without test hooks clean;
- `cargo test --locked --workspace --no-fail-fast`: 1708 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 180 root-ns tests ran through `bwrap` and passed, none skipped (176 plus four new).

The `crt-static` release build of `ud-root`, rebuilt after these changes, was searched for all 46 test-hook strings, the two new ones included. Only the two control strings match. As a control, the debug binary built with test hooks contains both new strings. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
