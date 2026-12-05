# GPT-6 Astra review P63: Task 20b Part 1

- **Review:** GPT-6 Astra, round P63 (2026-10-28), of Task 20b Part 1
  (exploration backend), commit `a18aed7` (`git diff 5988151..a18aed7`),
  in its own worktree.
- **Verdict:** changes requested: 6 High (C1–C6), 4 Medium (C7–C10).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P63)

> **CHANGES REQUESTED**
>
> 1. **P63-C1 — High: opening the root follows symbolic links.**\
>    [explore.rs:270](update-desk/crates/ud-adapters/src/explore.rs:270)\
>    `open_beneath` opens the root with ordinary `open`, without protecting either the root or its ancestors against symlinks. After settings canonicalize `/opt/apps`, replacing that directory with a link to another directory makes subsequent reads operate there. `openat2` protects only the relative lookup after this escape has happened.\
>    **Fix:** acquire the root descriptor through a no-symlink walk from a trusted anchor, and define how root identity is preserved across replacement. Test replacement of both the root and an ancestor.
>
> 2. **P63-C2 — High: filesystem aliases bypass path exclusions.**\
>    [explore.rs:441](update-desk/crates/ud-adapters/src/explore.rs:441)\
>    The regular-file check accepts hard links, and resolution permits mount crossings. An existing hard link named `package.json` to a denylisted JSON credential file can expose matching fields automatically; a consented innocuous filename can expose its entire contents. A bind mount of an excluded directory beneath an allowed root similarly passes lexical checks. No symbolic link is required.\
>    **Fix:** explicitly enforce an alias policy. A conservative implementation can reject multiply linked regular files and unapproved mount crossings, with separately authorized roots for intentional mounts. Do not claim that lexical matching establishes the identity of the underlying file. Add hard-link and bind-mount cases.
>
> 3. **P63-C3 — High: extraction truncates secrets before redaction.**\
>    [explore.rs:510](update-desk/crates/ud-adapters/src/explore.rs:510)\
>    `field()` cuts strings to 500 bytes before `redact_fields` runs. A saved opaque key beginning near byte 500 in a description leaks its prefix because the full matcher no longer exists. Changelog headings have the same problem at 80 bytes; engine keys are cut at 64 bytes. Final tool-response redaction cannot reconstruct the discarded suffix.\
>    **Fix:** redact complete extracted values and dynamic keys before applying any field limits. Test opaque saved keys crossing each cutoff.
>
> 4. **P63-C4 — High: npm violates both execution contracts.**\
>    [probes.toml:91](update-desk/templates/probes.toml:91)\
>    The allowed `npm ls` invocation does not disable logging or update notification. Inspection of the installed npm source shows startup creating cache/log directories, writing and rotating logs, and invoking an update notifier that can fetch registry metadata and write its timestamp. Thus ordinary exploration can write files and make an unsolicited network request.\
>    **Fix:** remove this entry until its complete startup behavior satisfies a reviewed contract, or enforce suitable switches and isolation. Test every supported entry explicitly with networking denied and filesystem writes observed; absence of npm must not produce a passing npm contract test.
>
> 5. **P63-C5 — High: the assistant chooses which launch receives session authority.**\
>    [discovery.rs:178](update-desk/crates/ud-store/src/discovery.rs:178)\
>    Session IDs are sequential integers, and any authenticated tool launch can claim an unbound session. An unrelated launch can enumerate IDs with `op=session`, claim another host’s pending session, obtain its request and roots, and then explore it. Binding prevents the *second* claimant; it does not authenticate the intended first claimant.\
>    **Fix:** bind sessions to the intended launch through owner-controlled orchestration before exposing them to tools. Check that binding on every operation. Random identifiers alone would only make guessing harder.
>
> 6. **P63-C6 — High: “one read” consent grants repeated reads.**\
>    [tools.rs:943](update-desk/crates/ud-assistant/src/tools.rs:943)\
>    An `allowed` consent is never consumed. After one approval, the assistant can repeatedly read that path, including after its contents change; parallel calls can all use the same consent. This exceeds DESIGN’s single-read authorization and the tool’s own consent message.\
>    **Fix:** atomically consume a one-use grant when authorizing the read, bound to the session and exact path. Specify failure/retry behavior and test concurrent consumption.
>
> 7. **P63-C7 — Medium: expiry is bypassed by session lookup and consent.**\
>    [tools.rs:877](update-desk/crates/ud-assistant/src/tools.rs:877), [discovery.rs:195](update-desk/crates/ud-web/src/routes/discovery.rs:195)\
>    Expiry is enforced only during reservation. An expired session with no subsequent reservation remains claimable, returns its request and roots through unlimited unbudgeted `session` calls, and accepts consent. The consent route also checks termination separately from writing the decision, allowing a race with `end`.\
>    **Fix:** enforce active-session conditions atomically for claiming and consent updates. Give session metadata access an explicit bounded, logged policy and reject expired sessions regardless of `ended_at`.
>
> 8. **P63-C8 — Medium: command-output path filtering misses valid excluded paths.**\
>    [explore.rs:757](update-desk/crates/ud-adapters/src/explore.rs:757)\
>    Splitting on whitespace destroys multi-component patterns containing spaces. For example, `/Users/demo/Library/Application Support/Google/profile` will not match the built-in browser-profile pattern. JSON escape sequences can likewise hide component names from the matcher.\
>    **Fix:** parse the known command output formats and check decoded path values. For diagnostic text, use conservative matching that preserves spaces and accounts for encoding. Add fixtures for both cases.
>
> 9. **P63-C9 — Medium: changelog extraction returns ordinary prose as versions.**\
>    [explore.rs:675](update-desk/crates/ud-adapters/src/explore.rs:675)\
>    Any line starting with a digit or `#`, containing any digit and any period, is returned. `1. Customer recovery password is orange-bicycle` passes and exposes free text without consent. This is not extraction of version headings.\
>    **Fix:** recognize supported release-heading forms and return only parsed version/date fields. Test numbered prose, unrelated headings and unregistered secrets.
>
> 10. **P63-C10 — Medium: the session audit omits operations and failures.**\
>     [tools.rs:928](update-desk/crates/ud-assistant/src/tools.rs:928)\
>     `session` calls and pre-reservation refusals bypass logging. Several post-reservation failures also return early: for example, a removed catalog host or unavailable checks consumes budget without recording an outcome. Consequently, “every operation logged” is not true.\
>     **Fix:** centralize operation finalization, covering refusals and internal failures, and reconcile reservations on every exit. Bound refusal logging so auditing cannot become an unmetered storage channel.
>
> Judgement on the requested points:
>
> 1. **Path safety:** plain-path validation and component-prefix selection are sound for ordinary UTF-8 paths; names containing `..` as a substring do not traverse. Lowercase matching is conservative. Denylisted ancestors remain denied even with overlapping roots. Linux blocks symlinks and magic links *beneath an already-opened root*. Root acquisition, hard links and mount aliases remain gaps. Non-UTF-8 names are rendered lossily, creating ambiguity rather than demonstrated traversal. The non-Linux walk blocks component symlinks but does not establish Linux-equivalent containment under concurrent directory renames.
>
> 2. **Reading:** `O_NONBLOCK` and descriptor-based `fstat` correctly address FIFO blocking and reject nonregular files before reading. Opening a device can nevertheless have effects before rejection. A pathname swap after opening cannot redirect the descriptor; in-place writes can still change its contents. The 1 MiB input bound is enforced. Consented text is redacted before the 64 KiB output cut; extracted fields are not. Parser input is bounded, but hostile nesting/resource behavior lacks demonstrated coverage. Front-matter descriptions are explicitly allowlisted; changelog prose is not.
>
> 3. **Run:** matching is exact, including the expanded fixed Python reader; arbitrary executable paths and arbitrary Python code are refused. Local and SSH transports enforce `/` and a fixed environment. Transport output limits and timeouts exist; SSH timeout does not prove remote descendants have terminated. Reviewed version entries are consistent with DESIGN 3.1, subject to trusted installed executable identity. Output filtering needs correction.
>
> 4. **Budgets and sessions:** reservation is atomic. `refund_discovery` itself can increase bytes above the original allocation, though I found no assistant-reachable arbitrary-refund path: the current caller refunds once, bounded by its reservation. Session binding, expiry and auditing need changes. Consent requests consume operations, limiting distinct requests to the session’s operation budget. Adapter output can exceed 64 KiB while accounting clamps at 64 KiB; the outer 32 KiB tool-response cap limits actual model exposure but does not make the recorded adapter size accurate.
>
> 5. **Owner routes:** settings and consent require recent authentication; session start/end require owner authentication and sit on the owner router. I found no newly exposed assistant route for changing these settings. Consent lifecycle and the unbudgeted `session` operation remain defective.
>
> 6. **Registry contracts:** required contract fields are checked for presence, not truth. npm’s contract is false. Python startup hooks are an explicitly accepted existing trust assumption, but “no network” and “no writes” cannot describe arbitrary startup hooks or uncompiled imported modules. No comparable concrete dpkg-query violation was established.
>
> 7. **Tests:** useful coverage exists for ordinary symlinks, descriptor swaps, exact argv and concurrent reservations. Several names overstate coverage: “after resolution” does not test hard links or root replacement; the swap test correctly reads the original descriptor rather than refusing that in-flight read; “every operation” covers selected completed paths. The no-writes test can skip entries, ignores command exit status, and compares filenames rather than contents. The local-module test places a module in an unrelated temporary directory without making that directory a search location. The reported mutation results do not close these gaps.
>
> **Verification:** Read-only review of `5988151..a18aed7`, with HEAD confirmed at `a18aed7`, against the requested requirements/design/plan sections, implementation, tests and supporting transport code. Inspected installed npm source without executing npm. Cargo is absent; I did not run Rust tests, clippy, mutation tests or real Pi, and did not independently reproduce the author’s reported totals. No network requests, prohibited-directory reads or repository changes were made; the worktree remained clean.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P63-C1 | The root was opened following links | The root is opened from `/` with `openat2(RESOLVE_BENEATH \| RESOLVE_NO_SYMLINKS)` (elsewhere an `O_NOFOLLOW` walk), so neither the root nor an ancestor may be a link. A root replaced by a real directory is still that path, which the owner authorized. | `replaced_root_or_ancestor_not_followed`: the root, then an ancestor, replaced by a link. Both are refused. | Resolved |
| P63-C2 | Hard links and mounts bypassed exclusions | A regular file with more than one link is not read, for extraction or consent. Beneath a root, `RESOLVE_NO_XDEV` refuses another filesystem (elsewhere, a device comparison at each step); a mounted filesystem needs its own root. DESIGN no longer claims that a path check identifies the file. | `hard_linked_file_not_read`: a credentials file linked as `package.json`, and a consented path. `other_filesystem_under_a_root_refused`: `/proc` under a root of `/`. Bind mounts need privileges the build host does not grant; they meet the same `EXDEV`. | Resolved |
| P63-C3 | Extraction cut before redaction | `field()` keeps values whole. `redact_fields` redacts every value and key, then cuts values to 500 characters and keys to 64. | `manifest_read_by_structured_extraction_only`: a saved key starting 10 bytes before the description cut, and one in an `engines` key past 64. Neither leaks. | Resolved |
| P63-C4 | npm violated both contracts | The npm entry is removed; its listing stays the owner-run `npm_global_list` (registry `rev` 4). The Python contract now names only the reader, and says the account's start-up hooks fall outside it. The no-writes test requires every entry's program, checks exit status, and compares file contents. A new `explore_entries_succeed_offline` test (`#[ignore]`) runs every entry in a loopback-only network namespace. The local-module test now uses only the home directory, which a run from the home would search. | `explore_entry_makes_no_writes`; `explore_entries_succeed_offline`, which passed under `unshare -rn`. `explore_runs_only_registry_argv` now refuses `npm ls`. | Resolved |
| P63-C5 | The assistant chose which launch got authority | Starting a session needs a running assistant session, and binds the session to that launch (`live_launch`). The tool checks the binding on every operation; there is no claim step. A refused launch is not logged against the session. | `session_bound_to_one_launch_and_its_host`: another launch is refused, even first. `session_bound_to_the_running_assistant` (web). | Resolved |
| P63-C6 | One consent allowed repeated reads | A consent is a one-read grant. `take_consent` turns `allowed` into `used` in one statement when the read starts (migration 0019 adds `used`); a read that then fails has still used it. Asking again turns a used grant back into a request. | `consent_allows_one_read` (20 threads, one wins); `consented_read_only_once_and_only_for_that_path`. | Resolved |
| P63-C7 | Expiry was bypassed | The tool refuses a session that has ended or expired, for every operation. `session` is budgeted and logged like the others. The consent answer and the taking of a consent each check the session in the same statement that writes. | `expired_session_answers_nothing`; `consent_closed_with_the_session`. | Resolved |
| P63-C8 | Output filtering missed paths with spaces or escapes | Each `/` in a line starts a candidate path running to the end of the line, so spaces stay inside components. The line is also checked with JSON escapes (`\/`, `\uXXXX`) decoded. | `listing_and_command_output_omit_denylisted_paths`: an `Application Support` path, and `\/`- and `/`-escaped credential paths. | Resolved |
| P63-C9 | Changelog prose came back as versions | Only Markdown headings whose text begins with a version (optionally `[…]` or `v`) are taken; the result is that version and an ISO date, nothing else. | `hostile_document_cannot_widen_reads`: numbered prose, indented prose with a version, unrelated headings and instructions. | Resolved |
| P63-C10 | The audit missed operations | `host_explore` checks the binding and activity, then reserves, then runs the operation in `explore_op`, then refunds and logs on every exit, including refusals and internal failures. Logging is bounded by the operation budget, since nothing is logged without a reservation except the one refusal that ends the session. | `every_operation_logged`: session, list, read, consent, outside roots, allowed and refused runs, and an invalid op. Eight logged, eight charged. | Resolved |

**Corrected in P64** ([astra-p64.md](astra-p64.md)). Three claims above
were wrong.
- *P63-C3 and the DESIGN text:* the field limits are 500 and 64 **bytes**,
  not characters.
- *P63-C8:* taking every `/` through the end of the line kept trailing
  punctuation in the last name, so `"/home/u/.netrc"` and `/home/u/.env:
  denied` were not matched. The decoder handled neither surrogate pairs
  nor control escapes, and changed malformed `\u` escapes. Rescanning
  every suffix was also quadratic in the line.
- *P63-C10:* an operation running when the launch was retired was neither
  refunded nor logged, and racing calls could each log
  `budget_exhausted`, so "every exit" and "the one refusal that ends the
  session" did not hold.

**On the other remarks:**
- *`refund_discovery`* is called once per reservation, with at most what was reserved.
- *The non-Linux walk* now also compares devices; it is not exercised on this Linux build host.
- *Device files:* opening one with `O_NONBLOCK` before the type check is unchanged; the denylist and roots are what keep devices out of reach.
- *Recorded sizes* are the tool's result sizes, capped at the reservation.

**Mutation checks.** Each was run against the changed code, one at a time.
- **Totals:** 32 mutations. 31 were detected on the first run. *Any line a heading* survived until an indented prose line with a version was added to the changelog test; it is now detected.
- **Mutations added for P63:**
  - *root opened following links*;
  - *mounts crossed*;
  - *hard links read*;
  - *field cut before redaction*;
  - *any line a heading*;
  - *JSON escapes not decoded*;
  - *consent reused*;
  - *answer after the session*;
  - *consent taken after the session*;
  - *any launch*;
  - *expiry not checked*;
  - *session op unbudgeted*;
  - *operations not logged*;
  - *start not bound*.

**Verification.** On the build host: `cargo test --workspace`: 867
passed, 12 ignored; clippy with `-D warnings` clean; `cargo fmt --check` and
`git diff --check` clean. `explore_entries_succeed_offline` passed inside
`unshare -rn` with loopback only. The extension and the session were not
changed, so the real-Pi tests were not rerun.
