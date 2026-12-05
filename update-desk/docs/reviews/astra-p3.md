# GPT-6 Astra review P3: findings and responses

- **Review:** GPT-6 Astra, round P3 (2026-10-26), verifying the answers to
  P2 ([astra-p2.md](astra-p2.md)). The first attempt never ran: the
  provider's content filter rejected the brief. The round was resent with
  the same scope in neutral review language.
- **Reviewed:** through `b9835a7`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** code changes required: 2 Important (C1, C2) and 2 Minor (C3,
  C4). Design changes required before Task 20a: 3 Important (D1–D3) and 1
  Minor (D4). No Critical findings.
  - Resolved: P2-C1, P2-C3, P2-D3 and P2-D5.
  - Partially resolved: P2-C2, P2-D1, P2-D2 and P2-D4.
- **Responses:** Opus 5.5, in `6c402ef` (code) and in the commit that adds
  this file (design).

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references; nothing else is
changed.

---

## Part 1 — Review text (P3)

> P3 still requires changes in both code and design. **No Critical findings.** The repository is unchanged.
>
> **P2 disposition**
>
> - **C1 — Resolved for the reported defect.** A `b0f4924` → HEAD upgrade advanced catalog/probe revisions from 1 to 2, removed the old observation from publication, retained its history, and invalidated old trust. A separate trust-renewal boundary issue is below.
> - **C2 — Partially resolved.** The planted `pip.py`, user-site startup hooks and entry points no longer run. Other user-site modules still execute through dependency imports.
> - **C3 — Resolved.** The retry is limited to `AlreadyRunning`; production locking is unchanged. Thirty complete revisions-suite repetitions passed.
> - **D1 — Partially resolved.** The candidate check addresses the eligible-versus-installed distinction, but custom candidate reliability remains underspecified.
> - **D2 — Partially resolved.** Effect sets, member verification and remedy resource inheritance address the original omissions. Listing completeness and failure handling remain unspecified.
> - **D3 — Resolved for upstream revalidation.** The specification now freezes selection rules and adapter revision, places revalidation before dispatch, and rechecks authorization after blocking I/O.
> - **D4 — Partially resolved.** The principal OS gates, rejection tests and artifact qualifications are corrected. Some contradictory claims remain.
> - **D5 — Resolved.** Task 22 explicitly owns the staged read helper, confinement tests and refusal until review.
>
> The **code findings** are:
>
> **P3-C1 — Important: both Python readers still execute user-site code.**
>
> Locations: `crates/ud-core/src/templates.rs:1051`, `crates/ud-adapters/src/discovery.rs:18`.
>
> Both scripts insert the user site into `sys.path` **before** importing `importlib.metadata`. That import loads dependencies, including `email`.
>
> A synthetic user-site `email.py` wrote a marker, printed a fabricated result and exited successfully. Through the actual application APIs:
>
> - `probe_installed(PipVersion)` accepted `9.9.9` as `MetadataOnly`.
> - `discover(PipList)` produced a fabricated package suggestion.
> - Python also created `__pycache__` in the user site.
>
> Additionally, `-I` still processes interpreter-level site hooks: a synthetic virtual environment's `.pth` file executed under the same invocation.
>
> **Fix:** keep metadata search paths separate from executable import paths; never insert the user site into `sys.path`. Establish a reviewed startup contract that also handles global-site hooks, potentially using `-S` with explicit metadata roots. Test dependency shadowing and interpreter-site startup hooks.
>
> **P3-C2 — Important: output limits do not bound metadata reads or memory use.**
>
> Locations: `crates/ud-core/src/templates.rs:1051`, `crates/ud-adapters/src/discovery.rs:18`.
>
> `importlib.metadata` reads complete metadata files. Discovery accumulates all distributions before emitting JSON; the Rust limits apply afterwards.
>
> A synthetic 128 MiB sparse `METADATA` file caused both readers to exhaust a reviewer-imposed 96 MiB address-space limit before producing output. Production supplies no equivalent memory bound. A FIFO named `METADATA` blocked until the test timeout. A directory containing 2,001 ordinary packages completed, but all 2,001 were emitted before the application's 1,000-suggestion cap.
>
> **Fix:** bound file reads, directory traversal and accumulated data before allocation; reject special files and handle symlinks explicitly. Return a classified failure or explicit capped result.
>
> **P3-C3 — Minor: discovery does not canonicalize Python package names correctly.**
>
> Location: `crates/ud-adapters/src/discovery.rs:18`.
>
> Lowercasing and replacing underscores does not normalize dots or repeated separators. Synthetic metadata for `Demo.Pkg 1.2.3` and `demo-pkg 9.0.0` produced two suggestions with the **same record ID and conflicting versions**. The installed probe selected one distribution.
>
> **Fix:** use Python package-name canonicalization—collapse `[-_.]+` to `-`, then lowercase—and apply consistent precedence in discovery and installed checks.
>
> **P3-C4 — Minor: the longer execution context can prevent renewed trust.**
>
> Locations: `crates/ud-core/src/catalog.rs:767`, `crates/ud-core/src/templates.rs:844`.
>
> A valid synthetic SSH context previously occupied 496 bytes. Adding the contract makes it 529 bytes, exceeding the parser's 512-byte limit. Old stored trust loads and becomes stale, but the confirmation route generates a replacement that catalog validation rejects.
>
> **Fix:** use a bounded digest of a structured execution context, or make generation and validation limits consistent. Add a renewal test near the boundary.
>
> For ordinary contexts, serialization and renewed trust work. `import-catalog` still rejects custom commands, so the contract string does not introduce an import authorization bypass.
>
> The **design findings** are:
>
> **P3-D1 — Important: permission to run a candidate command is not evidence that it models the updater.**
>
> Locations: `docs/DESIGN.md:542`, `docs/DESIGN.md:181`.
>
> The custom-command trust flow authorizes execution; it does not establish semantic correctness. An assistant can propose a stable-channel listing while the updater uses a beta channel or another configured repository. Both commands can be owner-trusted, yet the query returns the approved version while the updater predictably selects another version—without any intervening race.
>
> **Fix:** specify a paired candidate/update contract covering source, channel, configuration, execution context and parsing. Define how that correspondence is established. If custom correspondence is only owner-attested, disclose that limitation rather than treating command trust alone as independently established candidate evidence. Include a mismatched-source/channel test.
>
> **P3-D2 — Important: collateral verification lacks a complete, fail-closed contract.**
>
> Locations: `docs/DESIGN.md:561`, `docs/DESIGN.md:695`.
>
> A "frozen listing" does not specify its coverage, completeness or failure semantics. For example, a manager's default listing returns only its first page; an updater changes component 101, while the visible before/after lists match.
>
> The specification also does not explicitly require candidate checks for every affected member, including members approved as *unchanged*. A primary candidate can match while a known secondary change is detected only after execution.
>
> **Fix:** freeze the listing argv/parser/context, manager scope, stable component identities, pagination/completeness rules and limits. Require complete pre-checks before dispatch; failed or incomplete post-checks must prevent success. Compare additions, removals and versions, and revalidate the candidates of all affected members. Add truncation, query-failure and secondary-candidate tests.
>
> These checks establish observed inventory changes, not absence of arbitrary filesystem effects; retain that distinction.
>
> **P3-D3 — Important: Task 20a cannot represent the newly required candidate commands.**
>
> Locations: `docs/PLAN.md:1191`, `docs/DESIGN.md:542`.
>
> `ProposedCommand.purpose` permits only `installed_version | update_step`, while the revised design requires assistant-proposed candidate commands with parsers. Custom collateral listings likewise have no specified representation or trust flow.
>
> An implementation following Task 20a literally must reject these proposals or overload unrelated command roles.
>
> **Fix:** allocate explicit candidate and collateral-probe types, their association with update steps, parser configuration, individual trust, persistence and snapshot inclusion. Add round-trip and changed-command/context invalidation tests before implementing the schema.
>
> **P3-D4 — Minor: documentation still contains superseded claims and examples.**
>
> Locations: `README.md:49`, `docs/DESIGN.md:1417`, `docs/PLAN.md:1409`.
>
> The README still promises execution of exactly the displayed versions despite the acknowledged unpinned resolution window. Exploration still exemplifies the rejected `python3 -m pip` approach, and the plan's review matrix still calls `index_checked` non-ready unconditionally.
>
> **Fix:** distinguish frozen targets from guaranteed installed outcomes, replace obsolete Python examples, and qualify the old readiness summary.
>
> **Checks and limits**
>
> - Workspace tests, locked/offline with `-j 4`: **275 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Workspace/all-target clippy with `-D warnings`, formatting and diff whitespace checks passed.
> - Thirty revisions-suite repetitions passed.
> - Eight retained P2 regression tests passed; independent P3 reproductions confirmed the findings above.
> - User-site `.pth`, `sitecustomize`, `usercustomize` and entry-point fixtures did not execute through metadata enumeration. Dependency shadowing and interpreter-site hooks did.
> - Missing `importlib.metadata` was simulated: both scripts exited nonzero without results; application handling fails closed. A real Python below 3.8 was unavailable.
> - `pip` was unavailable, so full `pip show` parity was not established. Suppressed `.pth` paths also preclude assuming universal equivalence.
> - No external requests, SSH connections, model inference or registry traffic. No prohibited directories or real credential material were read.
> - Removed **2.53 GiB** of allocated build output. Logs and reproductions remain in the P3 scratch directory.
> - Tracked-file checksums match the initial snapshot. Final `git status --porcelain=v1 --untracked-files=all` is empty; branch `main`; HEAD **`b9835a7a142dcb9d5bedf25ecea238f5c889eb4f`**.
>
> **Code verdict (`c70f264..HEAD`): changes required.**
> **Design verdict: changes required before Task 20a starts.**

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P3-C1 | Python readers still ran user-site code | `importlib.metadata` is gone. One fixed reader, `PY_METADATA_CODE`, serves both templates, run as `python3 -I -S -c <reader> version <name>` or `list`. `-I -S` gives no site start-up (no `.pth`, `sitecustomize` or venv hooks) and a `sys.path` of the standard library only, and the reader never adds a path. It scans the user and site directories (`site.getusersitepackages()`, `site.getsitepackages()`; importing `site` under `-S` changes no paths) as plain directories. | `venv_site_hooks_do_not_run` (a venv `.pth` hook); the planted user site now includes `email.py`, `re.py`, `json.py`, `stat.py` and `site.py`, and none runs. Mutations: dropping `-S` fails the venv test; the old `sys.path` insert followed by `import email` fails the shadowing test. | Resolved (`6c402ef`) |
| P3-C2 | Reads and memory unbounded | Directory scan of at most 20 000 entries, failing with exit 3 beyond that; symlinked entries skipped; metadata files opened `O_NOFOLLOW \| O_NONBLOCK`, regular files only, first 64 KiB read, only `Name` and `Version` parsed; `list` stops at 1001 entries, one past the caller's cap. | `metadata_reader_skips_fifos_and_bounds_reads` (a FIFO and a 128 MiB sparse `METADATA`, finishing under 15 s); `metadata_listing_is_capped` (the reader's own output is 1001 entries for 1100 packages). Mutations: no `O_NONBLOCK` blocks until the timeout and fails; no output cap fails. | Resolved (`6c402ef`) |
| P3-C3 | Name canonicalization | Canonical form `[-_.]+` → `-`, then lowercase, in both modes. Entries are sorted, and the first distribution of a name wins in both discovery and the version probe. | `package_names_canonicalized_consistently` (`Demo.Pkg 1.2.3` and `demo_pkg 9.0.0`: one entry, and the probe agrees). Mutation: the naive form fails it. | Resolved (`6c402ef`) |
| P3-C4 | Trust renewal over the length limit | Trust binds to `Catalog::trust_context`, a fixed-length `ctx1-sha256:<64 hex>` digest of the readable `execution_context`. The runner, the view and the trust confirmation route use it. | `trust_context_is_fixed_length_and_reloads_for_long_identity` (a 900-character identity path; context over 512 bytes; trust reloads). The existing web trust-renewal test passes with the digest. | Resolved (`6c402ef`) |
| P3-D1 | Candidate command trust is not correspondence | DESIGN 4.2 safeguard 3, **paired contract**: candidate and step form one frozen pair that declares source, channel or repository, configuration, execution context and parser. Built-in correspondence is part of template review. Custom correspondence is **owner-attested only**: a separate attestation with recent authentication, disclosed in Review as such, and void when any member, parser or context changes. Strict verification is the after-the-fact backstop. | Task 11: `owner_attested_pair_disclosed_in_review`, `mismatched_pair_channel_caught_by_strict_verification`. Task 20a: `pair_attestation_requires_recent_auth_and_trusted_members`, `changing_any_pair_member_or_parser_voids_attestation`. | Design resolved |
| P3-D2 | Collateral contract not fail-closed | Safeguard 5:<br>• candidate revalidation for **every** member, including *unchanged* ones;<br>• a frozen collateral listing (argv, parser, context, manager scope, stable identities);<br>• completeness required: pagination only with a verified total or end marker, and limits count as incomplete;<br>• before dispatch, incomplete means stop; after the step, incomplete means `verify_unavailable`, never success;<br>• additions, removals and versions are compared;<br>• Review states that this is observed inventory, not proof that nothing else changed. | Task 11: `secondary_member_candidate_change_stops_item`, `collateral_listing_truncated_before_dispatch_stops_item`, `collateral_listing_failure_after_step_is_verify_unavailable`, `collateral_change_beyond_first_page_detected`, `collateral_addition_and_removal_detected`. | Design resolved |
| P3-D3 | Task 20a cannot represent candidate commands | `ProposedCommand {id, argv, purpose: installed_version \| update_step \| candidate \| collateral_listing, parser, execution_context}`. Candidate and listing reference their step. The step, candidate, listing, effect set and source form the attested pair. Individual trust, persistence in the catalog revision, and inclusion in the snapshot. | Task 20a: `candidate_and_collateral_commands_round_trip_with_their_step`, `orphan_candidate_or_listing_refused`, plus the attestation tests above. | Design resolved |
| P3-D4 | Superseded claims | README: frozen hosts and steps aimed at approved versions, and for unpinned steps the result is checked afterwards; a different result is a failure. DESIGN 7.8 and PLAN Task 7 describe the isolated metadata reader instead of `python3 -m pip`. The PLAN review matrix qualifies `index_checked` with decision 13. Decision 13's row lists the paired contract and fail-closed listing. | Doc review. | Resolved |

**State after the responses:** 280 workspace tests pass (2 ignored helpers)
under umask 0022. Clippy and fmt are clean. On the disposable Debian test VM,
the new reader matched pip: 37 packages in both, and `requests 2.32.3`
from Debian's `dist-packages`.

**Not verified:** a real Python below 3.8 (no `os.scandir` context manager)
was unavailable; the reader would fail with an error, which the probe and
discovery treat as a failure, not as "no packages".
