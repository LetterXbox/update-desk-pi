# GPT-6 Astra review P202: Task 28 Part A, the command ledger

- **Review:** GPT-6 Astra, round P202 (2026-11-07), in its own worktree,
  of `git diff 5a7b8a3..9bed7d7`: PLAN M8 Task 28 Part A, made by Opus 5.5
  through a helper session. Migration 0036 adds the run record and the
  command ledger and rebuilds the claim tables; commands are admitted in
  the ledger before they are sent; account commands run as transient
  user units or `setsid` sessions; root commands are signed only for an
  admitted ledger entry; the 14.1 item 6 pre-start checks and the 5.7
  invariants are ported. Code read only; the reviewer did not compile or
  run the tests.
- **Verdict:** **changes required**, with eight findings (P202-C1 to C8)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `9bed7d7`.

---

## Part 1 — Review text (P202)

> **CHANGES REQUIRED**
>
> Reviewed `5a7b8a3..9bed7d7` only; `9708e25` was excluded.
>
> 1. **P202-C1 — High: the ledger’s replace guard misses the running-command index.**\
>    References: update-desk/crates/ud-store/src/migrations/0036_item_runs.sql:265, update-desk/crates/ud-store/src/migrations/0036_item_runs.sql:268.\
>    An `INSERT OR REPLACE` with a fresh command id, sequence and tool-call id, but the same run and `state='running'`, passes `run_commands_no_replace`. It collides with `run_commands_one_running` and can silently replace the existing running command. With recursive triggers disabled, the delete trigger does not protect that row. This loses the record of an already dispatched command.\
>    **Fix:** include this partial-index collision in the insert guard. Add a regression case using distinct identities while the original command remains running.
>
> 2. **P202-C2 — High: account-command admission does not validate the actual destination.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:376, update-desk/crates/ud-exec/src/commands.rs:509, update-desk/crates/ud-exec/tests/commands.rs:526.\
>    Admission checks the host and account copied from `t.item`, but dispatch uses the independently supplied `t.host`. Keeping the genuine clicked item while supplying another host—or an SSH login for another account—passes admission and sends the command there. The test changes the item’s asserted identity too, so it misses this case. This is a defect in the reviewed library API, although `serve` does not expose it yet.\
>    **Fix:** derive or validate the execution destination and account against the persisted click before dispatch. Test changing only `RunTarget.host`, including its SSH account, address and port.
>
> 3. **P202-C3 — High: inactive or failed does not establish that a systemd command has no remaining processes.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:134, update-desk/crates/ud-exec/src/commands.rs:471, update-desk/crates/ud-exec/src/commands.rs:608.\
>    The poll omits `ControlGroup`, and the parser treats any inactive or failed unit as gone. A stop can time out with a process remaining in its cgroup while `ExecStopPost` has written the result. This path records the command as finished and permits subsequent work. The existing root-wrapper completion check retains the cgroup condition at update-desk/crates/ud-root/src/systemd.rs:140.\
>    **Fix:** require verified cgroup disappearance/emptiness as part of completion. Cover an inactive or failed unit with a result file and a surviving process.
>
> 4. **P202-C4 — High: a failed process query becomes “zero processes.”**\
>    References: update-desk/crates/ud-exec/src/commands.rs:143, update-desk/crates/ud-exec/src/commands.rs:630.\
>    In `ps | awk | wc -l | tr`, failure of `ps` or `awk` can produce a successful final command and `procs=0`. With a result file present, the desk then finishes the command even if background processes remain. A missing or incompatible `ps`, or an enumeration failure, therefore defeats the completion check.\
>    **Fix:** check process enumeration and parsing separately; publish a count only after successful enumeration. Treat failures as inconclusive and eventually uncertain. Test the actual polling script’s failure paths.
>
> 5. **P202-C5 — Medium: completion polling can quarantine a normally completed command.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:123, update-desk/crates/ud-exec/src/commands.rs:134, update-desk/crates/ud-exec/src/commands.rs:610, update-desk/crates/ud-exec/src/commands.rs:660.\
>    Both scripts read the result file before checking whether execution has ended. A command can write its result and exit between those observations. The resulting poll says “no result, now gone,” immediately making the run uncertain despite the result being available. The fake host updates these facts together and misses the interleaving.\
>    **Fix:** re-read the result after establishing termination, or use a bounded confirming read before declaring it missing. Cover this interleaving on both paths.
>
> 6. **P202-C6 — Medium: failed stop delivery can leave polling running indefinitely.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:563, update-desk/crates/ud-exec/src/commands.rs:606, update-desk/crates/ud-exec/src/commands.rs:617, update-desk/crates/ud-exec/src/commands.rs:631.\
>    If stop calls keep failing but polls still report an active systemd unit, `stop_delivered` stays false, the settling counter never applies, and the grace check excludes the known-active case. Similarly, a session with a result and surviving processes repeatedly retries failed stops without reaching the deadline check. Neither path necessarily becomes uncertain.\
>    **Fix:** impose a bounded stop/recovery interval on every unresolved branch, independent of successful stop delivery. Add cases where polling succeeds continuously but stopping fails continuously.
>
> 7. **P202-C7 — High: root-command completion discards output-integrity evidence.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:843, update-desk/crates/ud-exec/src/commands.rs:857, update-desk/crates/ud-adapters/src/root.rs:1648.\
>    `send` records missing or inconsistent output in `OutputLog`; it can still return a terminal reply. `settle_root` immediately finishes, and `root_result` retains only `.text`, discarding `discontinuous` and other flags. For example, output received during a running poll can disappear before the terminal poll, yet the command finishes instead of becoming uncertain.\
>    The same lifecycle also stops fetching at the first terminal reply: a command producing 100 KiB before that reply supplies only the first 64 KiB chunk, silently losing the remainder. Conversely, repeated running polls can accumulate the log’s 1 MiB maximum rather than Part A’s 256 KiB limit.\
>    **Fix:** reconcile output integrity and drain the permitted output before recording completion; retain explicit truncation/withholding metadata, enforce the command limit, and make missing or discontinuous required output uncertain.
>
> 8. **P202-C8 — Medium: truncating before redaction can expose a saved secret’s prefix.**\
>    References: update-desk/crates/ud-exec/src/commands.rs:205, update-desk/crates/ud-exec/src/commands.rs:723, update-desk/crates/ud-exec/src/commands.rs:739.\
>    Account output is read to the limit plus one byte, truncated, and only then redacted. If a known secret straddles that boundary, the redactor receives only its prefix and cannot match the complete secret. That prefix is persisted and returned.\
>    **Fix:** use boundary-aware redaction with sufficient lookahead or conservative tail withholding, following the existing output-redaction machinery. Test secrets crossing the output boundary.
>
> Non-blocking notes:
>
> - Admission commits before dispatch; the six-hour claim/start checks run inside write transactions. Root signing checks the persisted click item, admitted request and current wrapper scope. Allowing ledger-bound `status` and `cancel` for uncertain runs is appropriate.
> - Apart from C1, the claim-table rebuild appears to preserve the original guards, rows and counters. The rewind changes cover the new tables and trigger. Strengthen migration coverage with a genuine schema-35 fixture and elevated counters for all three rebuilt tables.
> - Canonical lock-key construction remains a caller obligation: `claim_run` accepts an arbitrary key. Part B should derive it from the persisted host/account or validate it centrally.
> - Writing Pi’s text to a file avoids systemd argument expansion of that text. The home-character restriction excludes the relevant expansion and quoting characters.
> - The macOS `setsid` gap is honestly recorded at update-desk/docs/DESIGN.md:10395. The dependency changes match the two existing workspace dependencies. I found no newly introduced private operational material.
> - The Part A/B/C division is explicit; this review does not demand the deferred state machine or tool integration.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All eight findings, and the two notes on migration coverage and the lock
key, are accepted and fixed. DESIGN 14.5 *As built (PLAN Task 28 Part
A)* records each change. PLAN Task 28 has a *Review P202* entry.
Migration 0036 had not been released, so it is edited in place.

| Finding | Response | Where |
|---|---|---|
| P202-C1 the ledger's replace guard misses the running-command index | The insert guard also refuses a second running row for the same run. It has to be a trigger, because `INSERT OR REPLACE` overrides a constraint's conflict rule. The other append-only tables in 0036 already guarded every unique key. A test lists every unique key of the 0036 tables, so a future key fails until it is guarded. | `ud-store/src/migrations/0036_item_runs.sql`, tests |
| P202-C2 account-command admission does not validate the actual destination | The target's host is now the host card, and the desk derives the login from it. Before anything is written or sent, the store compares the item, host id, address, port and SSH user with the click snapshot. It also checks the host's latest enrolment record and its recorded host key, refusing with `OtherDestination` or `NotTheClickedItem`. The pre-start checks use the same check, since their own reads also send. | `ud-exec/src/commands.rs`, `ud-exec/src/prestart.rs`, `ud-store/src/runs.rs`, tests |
| P202-C3 inactive or failed does not prove a systemd command has no processes left | The unit poll reads `ControlGroup` and whether `systemctl` itself succeeded. A unit counts as gone only if it is not found, or inactive or failed with an empty control group, as the wrapper decides. Any other reading establishes nothing. | `ud-exec/src/commands.rs`, tests |
| P202-C4 a failed process query becomes "zero processes" | The session poll takes `ps`'s exit status from an assignment, not through a pipeline, and `awk` refuses any line that is not one process-group id. A failure reports `procs=bad`, which establishes nothing. | `ud-exec/src/commands.rs`, tests |
| P202-C5 completion polling can quarantine a normally completed command | Both poll scripts read the unit or session before the result files. A "gone, no result" reading must also repeat once before the item becomes uncertain. | `ud-exec/src/commands.rs`, tests |
| P202-C6 failed stop delivery can leave polling running forever | Every unresolved branch becomes uncertain 5 minutes after the deadline or the stop decision, whichever is earlier, whether or not the stop was delivered. This applies to account and root commands. | `ud-exec/src/commands.rs`, tests |
| P202-C7 root-command completion discards output-integrity evidence | The root output log is capped at Part A's 256 KiB and reports the size the wrapper gave. Before recording a finished root command, the desk reads the rest of its output through `status`. The result keeps the truncation flag, the withheld byte count and the reported size. Output that no longer matches what the desk holds, a state change mid-read, a host that stops answering, or a started request with no output file makes the command uncertain. | `ud-adapters/src/root_output.rs`, `ud-exec/src/commands.rs`, tests |
| P202-C8 truncating before redaction can expose a saved secret's prefix | Every saved secret is found in all the output read before it is cut. When output runs past the limit, the redactor's lookahead before the cut is also withheld and recorded as `output_withheld_bytes`. | `ud-adapters/src/root_output.rs`, `ud-exec/src/commands.rs`, tests |
| Note: a genuine schema-35 migration fixture | A test builds a database from migrations 0001 to 0035 only, raises all three claim-table counters, and checks that they continue after the upgrade. | `ud-store/tests/runs.rs` |
| Note: derive the lock key centrally | `claim_run` derives the key itself from the snapshot's host and account, and no longer takes one. | `ud-store/src/runs.rs`, `ud-core/src/machine.rs` |

### Notes

- **Designer's calls:**
  - two consecutive "gone, no result" readings (C5);
  - a started root request with no output file is uncertain, while a request cancelled before it started needs none (C7);
  - the existing 5-minute grace serves as the single bound (C6);
  - a unit with a result but processes left in its control group is waited on within that bound, not stopped (C3);
  - the destination check also covers the pre-start reads (C2).
- **Honest limit:** the login's identity key id is not re-checked against the snapshot's `login_key_id`.
- **Tests:** 16 tests were added:
  - store tests for C1, the unique-key list and the schema-35 upgrade;
  - fake-host tests for each destination field, surviving processes, result-and-exit interleavings, failing stops, output limits and secrets across the cut;
  - four tests that run the real poll scripts under `/bin/sh` with stand-in `systemctl`, `ps` and `awk`, one with the host's own `ps` and a `sleep` in its own process group.
- **API changes for Part B:** `claim_run` takes no lock key; a command call names its item and its destination; the output redactor is shared.

### Verification

The helper ran fmt, clippy and the privacy scan; all were clean. `ud-root` is unchanged, so the release scan stands. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 2007 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests passed.

A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
