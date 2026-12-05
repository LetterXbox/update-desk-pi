# GPT-6 Astra review P107: apt's `partial/` through one sudo rule

- **Review:** GPT-6 Astra, round P107 (2026-10-29), in its own worktree,
  of `git diff d9395fa..308ca99`. That is the owner's decision for DESIGN
  3.7.3 (one sudo command), as implemented.
- **Verdict:** **changes required**: one Medium and two Low findings. The
  sudoers rule, the decision logic and the README instructions were
  otherwise judged sound. No private detail was found. The reviewer did
  not build or run the tests. The owner choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P107)

> **CHANGES REQUIRED** — the implementation appears conservative, but the execution contract overstates what `sudo` guarantees.
>
> 1. **P107-C1 — Medium — `update-desk/templates/probes.toml:142–144`.**\
>    `sudo -n` prevents prompting; it does **not** restrict sudo to local policy or prevent network access. Host configuration can involve remote policy, remote logging, and PAM/session hooks with additional effects. Consequently, “local rule only,” network “None,” and “writes nothing else” are unsupported guarantees. Existing broader sudo permissions can also allow the command without this particular rule.\
>    **Fix:** distinguish the fixed `ls` operation from host-configured sudo effects. Describe policy lookup, logging and session behavior as host-dependent; say the command fails when existing policy cannot authorize it noninteractively.
>
> 2. **P107-C2 — Low — `update-desk/crates/ud-adapters/tests/apt.rs:1254–1256`.**\
>    The new helper passes the same scan twice to `judge`, so these tests do not establish before/after stability or that `evidence()` invokes the command in both scans. The privileged-path tests silently return when run as root, so a passing test count does not establish that their assertions executed.\
>    **Fix:** add distinct before/after cases, including empty→nonempty and nonempty→empty, and verify two invocations through `evidence()`. Cover output overflow, timeout, signal termination, unrelated listing problems, and SSH destination/account routing. Ensure these tests execute under an unprivileged account. The fingerprint assertion currently establishes only that `/usr/bin/ls` appears, not that the complete argv contributes.
>
> 3. **P107-C3 — Low — `update-desk/docs/DESIGN.md:1247–1255`.**\
>    “Empty output means … empty” omits successful exit and complete capture; “the listing runs in each … scan” omits its conditional trigger. Earlier text at lines 1173–1175 still says “both” commands and revision 6.\
>    **Fix:** specify **exit 0 with empty stdout**, with failures/overflow yielding an incomplete scan; say sudo runs independently in each scan only when required. Update the command count and revision.
>
> Other review conclusions:
>
> - The sudoers entry contains no argument wildcards and grants the specified root command. `-1A` includes hidden names except `.` and `..`; filenames cannot become options. Locale and unusual filenames do not make a successful nonempty listing empty. Directory enumeration errors produce a nonzero exit; stderr alone need not imply failure.
> - Local execution bypasses shell aliases and clears the environment. SSH routes through the configured remote account. The README correctly targets the account used **on each host**.
> - `visudo -f /etc/sudoers.d/update-desk` is appropriate; the filename is suitable for sudoers inclusion. Standard Debian `visudo` creates the file with the appropriate restrictive ownership/mode.
> - Only the exact `partial`/`Unreadable` mark is replaced. Other problems and caps remain blocking. Readable contents and directory metadata remain covered; the new boolean participates in stability. No newly introduced false-*No newer* race was identified, though these remain sequential observations, not an atomic snapshot.
> - Captured stdout/stderr are bounded and are not persisted or displayed by this path. Host sudo logging remains separate.
> - No private material was found in the diff.
>
> Review was **read-only, with no network requests**. No builds or tests were run; the reported test, clippy and VM results remain author claims.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P107-C1 | The execution contract promised a local rule, no network and no writes from sudo | Agreed. `[os.apt-partial]` now separates the fixed part, `ls` listing one local directory, from what the host configures for sudo. Policy lookup, plugins and PAM, logging and session handling may write or use the network as the host set them up. It also says `-n` fails unless existing policy already allows the command, by the owner's rule or a broader permission. DESIGN 3.7.3 says the same. | Resolved |
| P107-C2 | Tests passed one scan twice, could return early as root, and did not cover failures, routing or the whole argv | Agreed. `remote_pass` runs whole `evidence()` passes on a simulated SSH host, whose staged helper reports `partial/` unreadable, so the tests do not depend on the account running them. `sudo_listing_runs_in_both_scans_on_the_rows_host` checks two sudo runs, each on the row's host and each with the exact argv. `sudo_listing_changing_between_scans_blocks_no_newer` covers empty then not empty, and not empty then empty. `sudo_listing_failures_leave_the_scan_incomplete` covers output over its cap, a timeout, a signal and a non-zero exit. `other_listing_problems_still_block_with_sudo` covers another listing problem. The fingerprint test asserts the whole argv, in order. The earlier local tests remain, skipped as root. | Resolved |
| P107-C3 | DESIGN left out the exit status, whole capture and the conditional trigger, and still said "both" commands and revision 6 | Agreed. It now says exit 0 with nothing captured on standard output means empty, and that any other result makes the scan incomplete. The listing runs in each scan independently, only when that scan could not list `partial/` itself. The registry bullet names revision 7 and "the registry commands". | Resolved |

**Mutation notes.** `templates/probes.toml` (the contract text; the argv
is unchanged, and the registry revision is now 8, as every change
requires); DESIGN 3.7.3; tests in
`ud-adapters/tests/apt.rs` and `ud-core/tests/catalog.rs`.

**Verification.** `cargo fmt` is clean. Clippy passes with
`--workspace --all-targets --locked -- -D warnings`. 1175 Rust tests
pass, and 13 are ignored. `git diff --check` passes. The new
text was searched for private hostnames, addresses, paths, account names
and catalog identifiers, and none was found.
