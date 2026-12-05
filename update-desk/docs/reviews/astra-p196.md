# GPT-6 Astra review P196: Task 27 Part E, fixes for review P194

- **Review:** GPT-6 Astra, round P196 (2026-11-07), in its own worktree,
  of `git diff 6d71465..69305e3`: the answers to P194, made by Opus 5.5
  through a helper session. The store keeps one trusted wrapper release
  and only a matching wrapper is actionable; the install page needs the
  enrolment of the host's current settings; the request key is made only
  by a CSRF-checked POST; the script restores an earlier sudoers rule on
  a failed global check. Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **changes required**, with one finding (P196-C1) and
  non-blocking notes. P194-C2, C3 and the rollback note were found
  closed; the startup residual was found acceptable and fail-closed. No
  private operational material was found.
- **Responses:** Opus 5.5 made the fix, through a helper session, in the
  commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`69305e3`.

---

## Part 1 — Review text (P196)

> **CHANGES REQUIRED**
>
> P194-C2, P194-C3 and the rollback note are closed. P194-C1 remains open for a stale capability record used by an in-flight checker.
>
> 1. **P196-C1 — High: the signer can continue using trust that a newer capability record withdrew.**
>
>    References: update-desk/crates/ud-adapters/src/root.rs:707; update-desk/crates/ud-web/src/request_keys.rs:184; update-desk/crates/ud-adapters/src/checker.rs:199; update-desk/crates/ud-adapters/src/checker_root.rs:106; update-desk/crates/ud-web/src/routes/monitoring.rs:1135.
>
>    `host_ready()` checks the supplied capability’s cached `wrapper_trusted` flag. The application signer does not compare that capability with the latest stored enrolment. Checker acquisition retains its earlier enrolment across asynchronous work.
>
>    **Failure scenario:** a checker starts while wrapper A is recorded as trusted. The host’s wrapper is replaced with unsupported B, and a concurrent capability re-check records B as untrusted. The original checker subsequently signs using its retained A capability, whose trust flag remains true. It can send root requests—such as `deb-inventory`, or scheduled `apt-keep`—to B despite the desk already knowing B is untrusted. Invalidating the eventual checker result or Update row does not prevent those requests. Snapshot equality likewise cannot establish freshness when both supplied identities are stale.
>
>    **Suggested fix:** at the application signing boundary, validate the expected enrolment revision and wrapper against the latest stored enrolment and trusted release, coordinated with capability writes. Reject stale scopes before producing a signed request. Add a regression that pauses checker acquisition, records an untrusted wrapper, resumes acquisition and verifies that no further root request is signed.
>
> Non-blocking notes:
>
> - **Startup withdrawal and revisions are sound.** Release replacement and all affected hosts’ derived revisions share one immediate transaction. Startup performs this before serving or starting workers, and the instance lock excludes a competing desk process. Trust-bearing writes also check the trusted hash transactionally. Omitting false preserves earlier revision content; gaining or withdrawing trust changes the revision without rewriting history. The derived revision retains the observation and settings. References: update-desk/crates/ud-store/src/enrolments.rs:150, update-desk/crates/ud-store/src/enrolments.rs:234, update-desk/crates/update-desk/src/main.rs:475.
>
> - **Checker and click invalidation are appropriate.** `checker-9` makes older results unusable through the existing reliability-version check. The added row gate rejects an untrusted root wrapper. Keeping the observed wrapper identity in the snapshot preserves the click’s existing identity comparison. This does not resolve P196-C1’s earlier signing operation. References: update-desk/crates/ud-core/src/checker.rs:45, update-desk/crates/ud-core/src/reliability.rs:138, update-desk/crates/ud-core/src/update_row.rs:399.
>
> - **C2 and C3 are closed.** The shared settings-hash check covers dedicated login, destination and per-user accounts before key creation, and rejects stale downloads. GET/HEAD only retrieve the bundle/key; script retrieval without a key returns 404. POST uses the existing Origin, Fetch Metadata and CSRF guard, rejecting cross-site, absent-Origin and missing/wrong-token requests. Password mode requires recent authentication. References: update-desk/crates/ud-web/src/routes/install.rs:66, update-desk/crates/ud-web/src/routes/install.rs:283, update-desk/crates/ud-web/src/routes/install.rs:371, update-desk/crates/ud-web/src/lib.rs:797.
>
> - **The requested sudoers rollback is closed, with limited scope.** The checked root-owned file and protected directory make the hard link safe against non-root replacement. Its dotted name is ignored by both `#includedir` and `@includedir`, as confirmed in the installed sudoers manual. Failed global validation restores the previous inode, including its contents and mode, or removes the new rule when none existed. This is not whole-install rollback: wrapper/key/configuration writes already remain. An interruption between replacement and validation can leave the new rule active and the ignored backup present; a subsequent run removes that backup. Later lingering/package failures also leave completed changes installed. Documenting this interruption/retry limitation would help. Reference: update-desk/crates/ud-root-proto/src/bundle.rs:381.
>
> - **The corrupt-record startup residual is acceptable and fail-closed.** A parse failure aborts the transaction and propagates as a startup error, preventing partial trust withdrawal. Continuing with one host disabled would require an explicit quarantine mechanism; silently skipping it would weaken the invariant. Adding the affected host ID to the diagnostic and testing rollback after an earlier host was processed would improve recovery. References: update-desk/crates/ud-store/src/enrolments.rs:275, update-desk/crates/update-desk/src/main.rs:479.
>
> - **Other review results:** DESIGN/PLAN and the recorded designer’s calls agree with the implementation, apart from the incomplete signer guarantee above. The downgrade fixtures remove the new table before replaying migrations. I found no other regression in the scoped changes or newly introduced private operational material. The added tests cover the principal fixes but omit the stale-scope signing case; their reported execution results were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

The finding and both notes are accepted and fixed. DESIGN 14.4 *As built
(Part E)* has a new section, *The signer reads the latest record*. Item
5 now says the install rollback covers only the sudoers rule, and *The
trusted release* has a note on a corrupt record. PLAN Task 27 has a
*Review P196* entry.

| Finding | Response | Where |
|---|---|---|
| P196-C1 the signer can keep using trust that a newer capability record withdrew | A check scope now names the enrolment revision it was prepared under. Before signing, the application signer reads the host's latest stored record and the trusted release in a write-free `BEGIN IMMEDIATE` transaction (`Store::with_latest_enrolment`), and computes the signature inside it. Signing goes ahead only if all of these hold: the scope's revision is the host's latest; the latest record's actionable wrapper is the scope's wrapper and the trusted release; and the latest clock offset is within bounds. Otherwise the result is `stale_host_scope`, and nothing is signed. The checker's acquisition, scheduled `apt-keep` and inventory stop at the first such refusal, with no further request, no further `status` poll and no retry. They drop the wrapper facts already collected in that check. | `ud-adapters/src/root.rs`, `ud-store/src/enrolments.rs`, `ud-web/src/request_keys.rs`, `ud-adapters/src/checker_root.rs`, `ud-adapters/src/checker.rs`, tests |
| Note: the rollback is not a whole-install rollback | Documented: the wrapper, key and configuration writes stay. An interruption between replacing and validating the sudoers rule can leave the new rule active and the backup present, and a later run removes the backup. | `docs/DESIGN.md` |
| Note: name the host in the startup diagnostic for a corrupt record | The startup error names the host, and the whole transaction rolls back. A test covers rollback after an earlier host was processed. | `ud-store/src/enrolments.rs`, tests |
| Other notes (startup withdrawal; checker and click invalidation; C2 and C3 closed; the residual acceptable) | No change. | — |

### Notes

- **Ordering.** Every capability write (`record_host_enrolment*`, `trust_wrapper_release`) is a `BEGIN IMMEDIATE` transaction, and so is the signer's check. SQLite lets one connection at a time hold that write lock, so a capability write either committed before the check began, and is read, or starts after the signature exists. A lock wait beyond the busy timeout refuses, rather than skipping the check.
- **Designer's calls:**
  - The probe's own signed `status` is not gated. It is what notices a replaced wrapper, it starts nothing on the host, and its answer becomes a record only through the store's own checks.
  - A request sent before a refusal keeps running under the wrapper's own deadline; the desk just stops asking about it.
  - The latest clock offset is checked too, because a re-check can update it without making a new revision.
  - At this signer, a host whose latest record has no trusted wrapper now gets `stale_host_scope` instead of `no_wrapper`, since the new check runs first.
- **Run-scoped requests** are still refused by the signer; Task 28 must sign them through the same gate.
- **Tests:** six tests were added:
  - the scope check against the latest record and the trusted release;
  - acquisition paused at its first request while an untrusted wrapper is recorded, for an immediate answer and a `status`-only answer;
  - scheduled `apt-keep` with a scope stale before the check and with trust withdrawn during it;
  - the gate holding the write lock and writing nothing;
  - a corrupt record during withdrawal;
  - the web signer refusing a replaced scope for both an `act` and a `status`.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. `ud-root` and `ud-root-proto` are unchanged, so the release scan stands. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1942 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
