# GPT-6 Astra review P88: design for the owner input of 2026-10-29

- **Review:** GPT-6 Astra, round P88 (2026-10-29), in its own worktree,
  of the design pass for the owner input of 2026-10-29
  (`git diff ba9d452..3eec125 -- update-desk/docs`).
- **Verdict:** changes required: seven High, three Medium and one Low
  finding. No private detail was found. The owner choices Q1 to Q6 were
  not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 3.7, 5.6, 5.7 and 9.5 and PLAN Tasks 21b, 21d, 21c and
  22.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's local checkout are given as repository paths and line breaks
are written as backslashes.

---

## Part 1 — Review text (P88)

> **CHANGES REQUIRED.** Blocking findings remain. Q1–Q6 remain undecided. Review was read-only, confined to this worktree, with no network requests.
>
> 1. **P88-C1 — High — DESIGN 3.7, 3.3, 5.6; decision 21: the new universal read rule conflicts with accepted verification.**\
>    Section 3.7 forbids running the software being read, while 3.3 defines `verified` evidence through executing that software and requires it for approval. Registry version probes and 7.8 exploration still explicitly execute applications. B3/B4 address Homebrew only; A5 addresses npm selectability, not this broader contradiction. Implementing the universal rule literally disables existing verification; retaining the existing probes violates decision 21.\
>    **Fix:** state the precise scope of the rule and list the remaining conflict in 5.6. Define the evidence classification and approval consequences for each new metadata reader without silently changing existing gates.
>
> 2. **P88-C2 — High — DESIGN 3.7.1, 3.7.4 versus 7.8: bounded reads do not establish safe file access.**\
>    The Homebrew residual explicitly permits following links without containment. A receipt checked as regular can be replaced before the read, redirecting automatic discovery outside its permitted roots. A FIFO or device substituted at that point also defeats the intended regular-file read contract. The new runtime-state and manifest readers lack an equivalent descriptor-based access contract. Byte caps alone do not prevent these failures.\
>    **Fix:** specify race-safe, contained, regular-file reads and structured extraction for automatic readers. Where remote access requires Task 22’s helper, move that prerequisite earlier or keep the affected readers unavailable. Add real filesystem substitution tests; a fake transport refusing `brew` cannot test this property.
>
> 3. **P88-C3 — High — DESIGN 5.6 B3 and 4.2; PLAN Task 22: cached JSON is not yet a proven candidate/updater pair.**\
>    `HOMEBREW_NO_AUTO_UPDATE=1` does not, by itself, specify which source the updater resolves. The design does not bind API versus tap operation, formula/cask identity, cache location, supported Homebrew behavior, or revision/platform interpretation. For example, a cached core formula can report one version while the selected update resolves a tap-backed formula. Strict post-update verification detects the mistake only after an unapproved target has been installed.\
>    **Fix:** define and freeze the supported resolution mode and source identity, reject unsupported modes, and document how the candidate models that exact updater. Add contract tests exercising the supported Homebrew resolver; checking the environment flag and fake JSON output cannot establish correspondence.
>
> 4. **P88-C4 — High — DESIGN 3.7.3: unchanged refresh stamps do not prove a stable simulation input.**\
>    A host refresh can change APT list files while leaving the previous success stamp unchanged until completion. Both evidence scans can therefore match while the unlocked simulation reads a changing package universe. The design also does not explicitly require successful simulation exit and complete, internally consistent output before accepting zero. These gaps allow *No newer* without the claimed evidence.\
>    **Fix:** require successful, untruncated simulation output and define how an in-progress or intervening index refresh is detected or excluded. Test changing index contents with unchanged stamps, and a zero-summary result followed by failure.
>
> 5. **P88-C5 — Medium — DESIGN 3.7.3 lines 794–802; PLAN `apt_updates_found_always_shown`: the display rules contradict the test.**\
>    The first failing check wins, so a missing or stale stamp returns *Can’t verify* before a positive update count is considered. Yet the next rule and test require found updates always to be shown. A host with known pending updates and an old stamp therefore fails one of the two requirements regardless of implementation.\
>    **Fix:** separate observed pending updates from freshness confidence, or explicitly give positive findings precedence. Test positive counts with missing, stale and future stamps, and incomplete evidence.
>
> 6. **P88-C6 — Medium — DESIGN 3.7.2; PLAN Task 21b: command failure is incorrectly treated as proof of absence.**\
>    An unreadable or damaged dpkg database can make `dpkg-query` exit nonzero even though the package is installed. Reporting *not installed on this host* converts failed evidence into a negative inventory claim. Half-installed and unpacked packages also have local state and files despite being unsuitable as healthy installed evidence.\
>    **Fix:** distinguish confirmed absence, present-but-unhealthy package state, and query failure. Preserve access/transport/database errors as unknown or unavailable. Add tests for these failure classes, beyond `rc` and held-package fixtures.
>
> 7. **P88-C7 — High — DESIGN 5.7: pathname checks are vulnerable to replacement before use.**\
>    Checking each component with `lstat` before locking does not bind subsequent lock acquisition, canonicalization, fsyncs and database opens to the checked directories. A writable ancestor can be renamed and replaced between those operations, redirecting the store or causing different instances to lock different roots. The static symlink test in Task 21b will not catch this race.\
>    **Fix:** define descriptor-relative traversal and operations, ancestor trust requirements, and identity checks tying the lock and database to the same state root. Add an orchestrated ancestor-swap test.
>
> 8. **P88-C8 — High — DESIGN 5.7: database inspection leaves recovery side files outside the safety contract.**\
>    Existing-file checks cover the main database and `-wal`, but omit `-shm` and `-journal`. The immutable inspection ignores recovery state; a subsequent writable open can process a hot rollback journal before the proposed validation under `BEGIN IMMEDIATE`. Disabling checkpoint-on-close does not prevent that recovery. Thus “only then … change anything” is not established.\
>    **Fix:** specify validation and safe opening of every SQLite side file, including recovery behavior before schema acceptance. Test hot journals, nonregular side files, and side-file replacement—not just a foreign main database.
>
> 9. **P88-C9 — Medium — DESIGN 9.5 lines 3750–3751 versus 9.3: rewriting Origin removes the existing origin check’s meaning.**\
>    Unconditionally rewriting an incoming foreign Origin to the loopback origin makes it pass the backend’s comparison. Other CSRF defenses still matter, but this explicitly required independent check has been neutralized. The planned peer/boundary/identity test would not detect it.\
>    **Fix:** validate the original browser Origin against the public origin before any rewrite, or configure the backend to validate that public origin directly. Specify rejection of missing/foreign origins for mutations and add end-to-end proxy tests, including requests carrying an otherwise valid session and CSRF token.
>
> 10. **P88-C10 — Medium — DESIGN 3.7.1: formula inventory completeness is underspecified.**\
>     The formula listing selects only regular receipt files. A symlinked Cellar root or a rack containing only a symlinked/nonregular receipt can produce a successful empty listing. Unlike the Caskroom rules, there is no explicit root-presence or omitted-entry check. Treating this as complete can silently lose installed formulae and undermine a complete collateral inventory.\
>     **Fix:** enumerate and validate the root, racks, kegs and receipt types before declaring completeness. Specify cap/truncation handling and test missing or symlinked roots and nonregular receipts.
>
> 11. **P88-C11 — Low — PLAN Task 21b `multiple_kegs_need_opt_link` versus Task 22.**\
>     Task 21b’s inventory explicitly lists multiple-keg formulae without a version; opt-link selection belongs to the per-record reader introduced in Task 22. As placed, this test either asserts behavior contrary to the inventory contract or requires functionality deferred to a later task.\
>     **Fix:** move the test to Task 22, or explicitly introduce the shared keg-selection reader in Task 21b and distinguish its tests from inventory behavior.
>
> I found no concrete private hostname, credential, real catalog identifier, private filesystem path, or operational count in the reviewed additions.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P88-C1 | The read rule conflicted with `verified` evidence, which comes from running the program | Agreed. 3.7 now states the rule's scope. The new readers run no package manager or updater, and give `metadata_only` evidence. Registry `[version.*]` probes are unchanged and remain the only source of `verified` evidence. The gates are unchanged. Conflict A8 in 5.6 puts the question of acting on metadata-only rows to the owner, under Q1 and Q4. | Resolved |
| P88-C2 | Bounded path reads were not race-safe or contained | Agreed. The new 3.7.0 read contract works through descriptors: a configured root, `O_NOFOLLOW` per component (`openat2` beneath the root on Linux), an `fstat` check of the descriptor before reading, enumeration of an open directory, `readlinkat`, capped reads and extracted structure. Remote hosts and platforms without `openat2` use the staged read helper, moved forward to PLAN Task 21d, and until then read *reader unavailable*. The Homebrew and app readers use this contract. Tests swap entries on a real filesystem. | Resolved |
| P88-C3 | A cached JSON version was not a proven candidate for the updater | Agreed. B3 now binds one supported mode: API mode, core or cask taps as the receipt names them, and a fully qualified name. It freezes the cache file's identity and the platform tag, and preflight re-reads the cache. Other modes are not approvable. A recorded contract test against a disposable Homebrew installation gates approval of `brew_upgrade`. | Resolved |
| P88-C4 | Unchanged stamps did not prove a stable simulation input | Agreed. A lists identity (a digest of `/var/lib/apt/lists` and `partial/`) is read before and after the simulation. *No newer* needs it unchanged, the lists no newer than the stamp, and `partial/` empty. The simulation is usable only if it exits 0, is not truncated, has exactly one summary, and its counts agree with the parsed lines. | Resolved |
| P88-C5 | The display order contradicted *updates always shown* | Agreed. Found updates and *No newer* are separate claims. An unusable simulation is *update count unknown*. Found updates are always shown, with a freshness note when the stamp is missing, stale or in the future. Only *No newer* needs the freshness and settings conditions. | Resolved |
| P88-C6 | A failed query was treated as proof of absence | Agreed. Four results: `installed` (`ii`/`hi`); `absent` (dpkg's own *no packages found*, or `un`/`pn`/`rc`); `unhealthy` (half-installed, unpacked, half-configured, triggers, `R`, a remove or purge selection while files remain); and `query failed` (any other exit, stderr, field count or transport error), which reads *unknown* and never *not installed*. | Resolved |
| P88-C7 | Path checks did not bind the later operations to the checked root | Agreed. The state root is opened from `/` by descriptor with `O_NOFOLLOW`, and every ancestor must be trusted. Everything else is opened relative to the root, and the database through `/proc/self/fd/<root>`. The root's identity is pinned in the meta table and the descriptor chain is fsynced. Task 21b adds an orchestrated ancestor-swap test. | Resolved |
| P88-C8 | SQLite side files were outside the safety contract | Agreed. `-wal`, `-shm` and `-journal` must be absent or regular, owned, `0600` and singly linked. Any `-journal` refuses startup, so SQLite never rolls back from an unchecked journal. WAL recovery changes only `-shm`, and the schema, marker and root identity are checked again under `BEGIN IMMEDIATE` before anything else changes. Task 21b adds hot-journal and side-file tests. | Resolved |
| P88-C9 | Rewriting `Origin` emptied the Origin check | Agreed. The proxy passes the browser's `Origin` through, and the backend checks it against the configured public origin. A missing or foreign `Origin` is refused even with a valid session and CSRF token, and an end-to-end test covers that case. Only `Host` may be rewritten. | Resolved |
| P88-C10 | Formula inventory completeness was underspecified | Agreed. Completeness now needs the Cellar, every rack and every keg to be real directories with valid names, and every receipt to be a regular, singly linked file. Anything else, a type change or the caps (2000 racks, 20 kegs per rack) makes the inventory partial and names the entry. | Resolved |
| P88-C11 | The opt-link test was placed in the wrong task | Agreed. `multiple_kegs_need_opt_link` moved to Task 22 with the per-record reader. The Task 21d inventory lists several kegs without a version. | Resolved |

**Verification.** Documents only; `git diff --check` passes.
