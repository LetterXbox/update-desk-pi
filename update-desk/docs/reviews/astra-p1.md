# GPT-6 Astra review P1: findings and responses

- **Review:** GPT-6 Astra, round P1 (2026-10-25). It covered the fixes made
  after M1 acceptance and the design change from the owner decisions of
  2026-10-25.
- **Reviewed:** `c70f264..d32e33c`. The reviewer reported a clean checkout
  with HEAD unchanged at `d32e33c`.
- **Verdict:** code changes required (P1-C1). Design changes required before
  Task 20a starts: 5 Important findings (D1–D5) and 3 Minor (D6–D8). No
  Critical findings.
- **Responses:** Opus 5.5, in `bd65bbd` (code) and in the commit that adds
  this file (design). The owner decided the unpinned-update policy (D5) on
  2026-10-25 (DESIGN section 13, item 13).

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references; nothing else is
changed.

---

## Part 1 — Review text (P1)

> **P1 found one Important code regression and several design gaps. No Critical findings.** Reviewed `c70f264..d32e33c` without modifying the repository.
>
> **Code findings**
>
> **P1-C1 — Important: the new deserializers accept arrays as objects.**
> Locations: `crates/ud-adapters/src/upstream/github.rs:23`, `crates/ud-adapters/src/upstream/npm.rs:34`.
>
> Serde's derived struct deserializer accepts positional sequences. These malformed responses both return `Fetched` with release `9.9.9`:
>
> ```json
> // GitHub
> [["v9.9.9", false, false, null, null]]
>
> // npm
> ["demo", null, {"latest":"9.9.9"}, {"9.9.9":{}}]
> ```
>
> The projections then rewrite them into valid-looking objects, discarding evidence of the malformed shape. Against the accepted baseline parser, the npm input failed and the GitHub input contributed no release.
>
> **Fix:** enforce object-only deserialization for npm documents and every GitHub entry, while retaining streaming metadata skipping. Test arrays alongside numbers, strings, booleans and null, including a malformed entry among valid releases. Assert failure, empty releases and original-body retention.
>
> Both rejection assertions fail in the retained scratch reproduction.
>
> **P1-C2 — Minor: `FixtureFetch`'s new cap enforcement lacks a discriminating regression test.**
> Location: `crates/ud-adapters/src/fetch.rs:248`.
>
> Disabling this branch still passes all **33 existing upstream tests**. A future regression could therefore let fixture-backed tests accept responses production rejects.
>
> **Fix:** directly test a body exactly at the requested cap and one byte above it. My scratch boundary test passes against the current implementation. The fake also continues to ignore `Accept`; it cannot establish content-negotiation correctness.
>
> Other code conclusions:
>
> - **Projection round trips:** valid object inputs reproduced identical releases and projection bytes, including null/missing fields, drafts, prereleases and multiple dist-tags. The existing multi-page GitHub test also passes.
> - **Caps:** npm uses 32 MiB; PyPI, GitHub pages, generic upstream JSON and installed HTTP probes use 5 MiB. I found no incorrectly capped caller.
> - **Compatibility:** duplicate known fields now fail instead of using the previous last-value-wins behavior. This is a defensible fail-closed change; failures retain the original body. Existing observations load releases from stored `extra_json`, so these commits do not require rewriting historical evidence. New failed checks supersede previous successes through the existing publication rules.
> - **Evidence purpose:** the projections preserve the inputs needed to reconstruct release selection. They do not preserve original response bytes, GitHub assets or release-note text; DESIGN 3.2 now explicitly permits that limitation. Evidence retention remains a release requirement.
>
> **Design findings**
>
> **P1-D1 — Important: arbitrary file reads plus a denylist do not establish confidentiality.**
> Locations: `docs/DESIGN.md:1309`, `docs/DESIGN.md:1319`, `docs/DESIGN.md:1414`.
>
> An ordinary readable application configuration can contain an unregistered password under an innocuous filename. It need not match any listed path pattern or known-secret matcher. `read_file` would send it to the model provider. A README containing prompt injection can direct the assistant toward that file; wrapping the README in `<untrusted_source>` does not enforce the boundary.
>
> **Fix:** define owner-authorized exploration roots and permitted metadata/file classes, with additional consent for arbitrary content reads. Prefer structured extraction over whole configuration files. Apply exclusions to directory listings and command output too, and specify race-safe filesystem access. Treat redaction as defense in depth.
>
> Task 20b needs synthetic unknown-secret and hostile-document tests, including parallel budget exhaustion. Explicitly bind budgets to the owner-created session and define whether documentation fetches consume them.
>
> **P1-D2 — Important: allowlisted argv can execute code and cause side effects.**
> Location: `docs/DESIGN.md:1311`.
>
> The proposed `python3 -m pip list --format=json` can import `pip.py` from its working directory. The current local transport uses the configured home directory as cwd.
>
> A scratch-only reproduction used a synthetic home containing `pip.py`. With a cleared environment, the exact proposed argv returned `[]` and **created a marker file**. No network was involved. The registry-approved executable and arguments did not constrain the imported code.
>
> **Fix:** each exploration entry needs a reviewed execution context—cwd, environment, configuration/plugin loading, network behavior and filesystem effects—not merely an argv shape. Use isolated invocations or direct metadata readers where possible; reject entries whose automatic execution cannot meet the contract. Add process tests for local-module loading and unexpected writes/network attempts.
>
> **P1-D3 — Important: query-free documentation URLs remain an exfiltration channel.**
> Location: `docs/DESIGN.md:1328`.
>
> The assistant can encode information it read into:
>
> ```text
> https://docs.vendor.example/manual/<encoded-private-data>
> ```
>
> An allowed documentation domain still receives the path. Forbidding query strings does not prevent this.
>
> Moreover, the reused fetcher follows same-origin redirects. A loopback reproduction confirmed that a query-free `/docs` request follows a redirect to `/capture?token=synthetic`. Checking only the initial URL would not enforce even the stated query prohibition.
>
> **Fix:** bind automatic requests to backend-derived or owner-approved documentation resources, rather than accepting arbitrary model-composed paths. Define canonical origin/path rules and validate every redirect before sending it. Task 20b needs tests for path payloads, redirect-policy bypasses and forged domain matches.
>
> **P1-D4 — Important: Assistant Stop has contradictory v1 semantics.**
> Locations: `docs/DESIGN.md:1246`, `docs/DESIGN.md:741`.
>
> Section 7.6 still says v1 has no supervision and Assistant Stop affects no batch. Section 5.3 requires Stop to revoke delegation. Implementing the former could leave an approved supervised batch dispatchable after the owner presses Stop.
>
> **Fix:** make the revocation rule unconditional for bound supervised batches and preserve "no batch effect" only for unbound sessions. Task 21 should test Stop racing with dispatch, `needs_decision` racing with `ud_step_next`, configuration changes/key deletion, and remedies remaining blocked by existing quarantine.
>
> **P1-D5 — Important: Homebrew's proposed updater has no consistent approval policy.**
> Locations: `docs/DESIGN.md:1341`, `docs/DESIGN.md:503`, `docs/PLAN.md:1236`.
>
> The new text proposes `brew_upgrade` with a weaker guarantee merely disclosed in Review. Existing rules require enforced artifacts and exact approved targets, with no weak-guarantee override. If the available formula changes after approval, an unpinned upgrade can install a different version.
>
> **Fix:** explicitly keep this updater non-ready under existing rules, or design an installation method that enforces the approved target. A warning alone cannot relax the approval contract. Add Task 22 tests for upstream changes between review and dispatch.
>
> **P1-D6 — Minor: proposal and tool contracts still contain obsolete prohibitions.**
> Locations: `docs/PLAN.md:1062`, `docs/DESIGN.md:66`, `docs/DESIGN.md:1271`.
>
> Task 16 requires `record_suggest_rejects_raw_argv`, while Task 20a now requires suggestions to carry proposed argv. The anti-goal and prompt wording also prohibit commands more broadly than the newly authorized exploration policy.
>
> **Fix:** distinguish inert proposed commands from executable capabilities. Specify the Task 20a changes to suggestion types, persistence, tool schemas and validation. Retain rejection of raw argv inside built-in template parameters. Add tests that forged trust/provenance cannot authorize execution and that changing a proposed command or its execution context invalidates earlier trust.
>
> **P1-D7 — Minor: the record-card invariance test needs a precise boundary.**
> Locations: `docs/PLAN.md:1169`, `docs/DESIGN.md:445`.
>
> The rule is enforceable, including excluding `[upstream.expect]`, but "identical plans" is too broad: descriptive edits create a new catalog revision, and rendered plans include `catalog_rev`. Conversely, accidentally hashing the entire upstream table could make an `expect` edit invalidate published evidence.
>
> **Fix:** compare behavioral plan fields while allowing audit revision differences. Add a store-backed test proving that descriptive-only edits preserve probe revisions, published evidence and execution semantics. Explicitly exclude `expect` from adapter parameters and probe fingerprints. Task 20a's rendered-plan testing also needs Task 9 declared as a dependency, or that portion deferred.
>
> **P1-D8 — Minor: README still presents one unbuilt feature as available.**
> Locations: `README.md:122`, `README.md:52`.
>
> "Model provider and API key: chosen in the web page" lacks the planned qualifier; M3 is unbuilt. "Hosts, catalogs and keys … stay on your installation" also overstates the planned privacy boundary: selected context reaches the provider, and the provider receives its authentication key.
>
> **Fix:** mark GUI provider/key configuration as planned and distinguish local storage/no bundled private data from outbound provider requests. The opening milestone warning and "What it checks today" list otherwise align with the code.
>
> The proposed-command and remedy flows **do not inherently grant the model approval authority**: individual owner trust, a fresh frozen snapshot and backend verification remain explicit requirements. The major new exposure is automatic exploration. Prompt injection must be assumed capable of steering every operation that policy permits.
>
> **Checks and limits**
>
> - Workspace suite under **0077 and 0022**: each reported **266 passed, 0 failed, 2 ignored**. Two reported passes are browser-gated early returns.
> - Offline, locked clippy across the workspace and all targets, with `-D warnings`: passed.
> - Formatting and diff whitespace checks: passed.
> - Seven scratch Rust probes: five passed; two rejection assertions exposed P1-C1.
> - Four mutations were caught: npm cap reduction, removal of either projection, and removal of private test-directory permissions. Removing the fixture cap survived the existing upstream suite.
> - Synthetic Python exploration reproduction confirmed the side effect.
> - No external requests, real SSH, inference, registry traffic, deployment, migration or push. No prohibited directories, trial state or real credential material were read. Browser QA and external prior-art assertions were not independently verified.
>
> Deleted **2.50 GiB of build output**. Reproductions and logs remain under the reviewer's scratch directory.
>
> Final repository state: `git status --porcelain=v1 --untracked-files=all` empty; branch `main`; HEAD `d32e33c4c12130f11470c7cc80a87ffcee1993aa`. Repository unchanged.
>
> **Code verdict: changes required for P1-C1.**
> **Design verdict: changes required before Task 20a starts.**

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P1-C1 | Arrays accepted as objects | An `ObjectOnly<T>` wrapper (`upstream/mod.rs`) deserializes through `deserialize_map` only, so an array, number, string, boolean or null is refused, and `IgnoredAny` still skips metadata. It wraps the npm document and every GitHub entry. Failures keep the original body. | `npm_document_must_be_an_object`, `github_release_entries_must_be_objects` (malformed entries alone and among valid releases; also a top-level object for GitHub). Red before the fix. | Resolved (`bd65bbd`) |
| P1-C2 | Fixture cap untested | Boundary test at exactly the cap and one byte below the body length. | `fixture_fetch_cap_boundary`. Mutation-checked: removing the fixture's cap check fails it. | Resolved (`bd65bbd`) |
| P1-D1 | Reads plus a denylist do not establish confidentiality | DESIGN 7.8 now rests confidentiality on owner-authorized **exploration roots**, automatic **structured extraction** of metadata file classes only (allowlisted fields, never whole files), and **per-read owner consent** for anything else. Exclusions apply to listings and command output. Race-safe access is specified: `openat2` beneath the root without symlinks locally; remote `list_dir`/`read_file` only through a staged, hash-checked read helper (Task 22). Budgets belong to the owner-created session and are reserved atomically; documentation fetches count against them. Redaction is defence in depth. | Task 20b: `nothing_outside_roots_listed_or_read`, `manifest_read_by_structured_extraction_only`, `unknown_secret_config_needs_consent`, `hostile_document_cannot_widen_reads`, `listing_and_command_output_omit_denylisted_paths`, `symlink_swap_during_read_refused`, `parallel_calls_cannot_overspend_budget`, `docs_fetch_consumes_session_budget`, `remote_reads_refused_without_staged_helper`. | Design resolved |
| P1-D2 | Allowlisted argv can run code | Each `[explore.*]` entry carries a reviewed **execution contract** (cwd, environment, configuration and plugin loading, network, filesystem effects), and entries that cannot meet it are not admitted. The finding also applied to existing M1 probes, so `bd65bbd` fixes the code now: every local command runs from `/`, remote commands start with `cd /`, and pip probes pass `--disable-pip-version-check --no-input` (no online self-check, no cache write). | `commands_run_from_root_not_home`, `python_module_in_home_is_not_imported` (both red before), `ssh_argv_exact` (now expects `cd / &&`), `pip_version_argv_disables_self_check`, the discovery argv test. Task 20b: `explore_entry_imports_no_local_module`, `explore_entry_makes_no_writes`, `entry_without_contract_rejected_by_registry`. | Code fixed for M1 probes; design resolved |
| P1-D3 | Query-free URLs still exfiltrate | The model never composes a URL. `ud_docs_fetch` takes a **resource ID** from a backend-built list: URLs from structured extraction, upstream metadata the backend fetched, and owner-added URLs. Each is a canonical `https` origin with an exact host and a path, and has no query. The fetch follows **no redirects**; a redirect is reported for the owner to add. | Task 20b: `docs_fetch_by_resource_id_only`, `docs_redirect_not_followed_and_reported`, `forged_domain_suffix_refused`, `resource_with_query_refused`. | Design resolved |
| P1-D4 | Assistant Stop contradiction | DESIGN 7.6 now states that Assistant Stop and End session always revoke every batch bound to the launch, in the same transaction; with no bound batch they affect no batch. | Task 21: `assistant_stop_racing_dispatch_dispatches_nothing_later`, `needs_decision_racing_step_next_stops_item`, `config_change_or_key_delete_revokes_bound_batch`, `remedy_still_blocked_by_existing_quarantine`. | Design resolved |
| P1-D5 | Homebrew has no consistent approval policy | Owner decision 13 (2026-10-25) chose to allow unpinned steps **with safeguards**, rather than keeping them forbidden or allowing them with a warning only. The new `unpinned` class covers `brew upgrade`, `pip install`, `apt_install_exact` and owner-trusted custom update steps such as harness plugin updates. Safeguards (DESIGN 4.2): a per-item acknowledgement with recent authentication, inside the hash; a frozen approved target version; a fresh upstream fetch just before dispatch, where a change or fetch failure stops the item with nothing dispatched; and `verify_mismatch` for any other installed version, newer included. The remaining resolution window is disclosed. The readiness rule (3.3) and the 4.2 table are updated. | Task 10/11: `unpinned_step_needs_ack_and_recent_auth`, `approved_target_frozen_in_snapshot`, `upstream_changed_before_dispatch_stops_item`, `upstream_fetch_failure_before_dispatch_stops_item`, `installed_newer_than_target_is_mismatch`. Task 22: `brew_upgrade_is_unpinned_and_needs_ack`, `formula_version_changed_between_review_and_dispatch_stops_item`, `brew_env_disables_auto_update`. | Design resolved by owner decision |
| P1-D6 | Obsolete prohibitions | The anti-goal now forbids commands that run without owner trust and names the only exceptions: allowlisted exploration and the bound supervised step. The 7.7 prompt text matches. Task 16's test is renamed `record_suggest_rejects_raw_argv_in_template_params`. Task 20a specifies `ProposedCommand {argv, purpose, execution_context}` as a separate, inert field, with persistence, tool schema and validation. | Task 20a: `forged_trust_or_provenance_in_suggestion_cannot_authorize`, `changed_proposed_command_or_context_invalidates_trust`. | Design resolved |
| P1-D7 | Card invariance boundary | DESIGN 3.6: `[upstream.expect]` is excluded from adapter parameters and the probe fingerprint. A descriptive-only edit makes a new `catalog_rev`, while probe revisions, published evidence and plan behaviour stay the same. Task 20a declares Task 9 as a dependency. | Task 20a: `descriptive_edit_keeps_probe_revs_evidence_and_plan_behaviour` (store-backed), `expect_excluded_from_adapter_params_and_probe_rev`. | Design resolved |
| P1-D8 | README overstatement | GUI provider and key configuration is marked *planned, M3*. The privacy text separates local storage, and the absence of bundled data, from what the assistant sends to the chosen provider. Exploration limits and unpinned safeguards are described. | Doc review. | Resolved |

**State after the responses:** 272 workspace tests pass (2 ignored
helpers) under umask 0022 and 0002. Clippy and fmt are clean.

The new pip argv was also run against real pip on the disposable Debian
test VM, the way the transport runs it (`cd /`, fixed environment):
`show -- requests` printed `Version: 2.32.3`, `list --format=json` returned
the package list, and no `~/.cache/pip` was created.
