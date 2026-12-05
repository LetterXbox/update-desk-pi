# GPT-6 Astra review P2: findings and responses

- **Review:** GPT-6 Astra, round P2 (2026-10-26), verifying the answers to
  P1 ([astra-p1.md](astra-p1.md)).
- **Reviewed:** through `b0f4924`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** code changes required (P2-C1, P2-C2; Minor P2-C3). Design
  changes required before Task 20a: 4 Important (D1–D4) and 1 Minor (D5).
  No Critical findings. P1-C1, P1-C2, P1-D1, P1-D3, P1-D4, P1-D6, P1-D7 and
  P1-D8 were resolved; P1-D2 and P1-D5 were partially resolved.
- **Responses:** Opus 5.5, in `3fe8547` (code) and in the commit that adds
  this file (design).

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references; nothing else is
changed.

---

## Part 1 — Review text (P2)

> **P2: code changes required; design changes required before Task 20a starts. No Critical findings.**
>
> Reviewed through `b0f4924a75f263b6157ccdeaae5362426aabb365`. The repository is unchanged.
>
> **P1 disposition**
>
> - **P1-C1 — Resolved.** `ObjectOnly` rejects positional arrays, scalars and null. Mixed GitHub pages fail without releasing partial results, and failures retain the offending body. Independent reproductions passed.
> - **P1-C2 — Resolved.** The fixture boundary test distinguishes exactly-at-cap from one-byte-over. Removing the cap makes it fail.
> - **P1-D1 — Resolved at design level.** Authorized roots, structured extraction, individual consent, race-safe access and atomic session budgets address the finding.
> - **P1-D2 — Partially resolved.** Execution contracts are specified, and `/` blocks the original home-directory import. Python user-site imports remain executable, and the cwd change does not invalidate affected evidence or trust; see C1–C2 below.
> - **P1-D3 — Resolved at design level.** Backend-owned resource IDs remove model-composed paths; documentation fetches explicitly prohibit redirects. These remain Task 20b requirements, not implemented protections.
> - **P1-D4 — Resolved at design level.** Stop and End session consistently revoke bound batches; the plan includes dispatch-race and quarantine tests.
> - **P1-D5 — Partially resolved.** Decision 13 establishes an owner-authorized policy, but its safeguards and surrounding specifications remain incomplete; see D1–D4.
> - **P1-D6 — Resolved at design level.** Proposed commands are separate inert fields, with individual trust and rejection of forged authorization.
> - **P1-D7 — Resolved at design level.** The invariance boundary excludes audit revision differences, explicitly excludes `expect`, and adds Task 9 as a dependency.
> - **P1-D8 — Resolved for the original finding.** Provider configuration is marked planned and outbound provider disclosure is corrected. Decision 13 introduces a separate overstatement noted below.
>
> **Code findings**
>
> **P2-C1 — Important: changing cwd preserves evidence and trust from the previous execution context.**
>
> Locations: `crates/ud-adapters/src/transport/local.rs:66`, `crates/ud-adapters/src/transport/ssh.rs:45`, `crates/ud-core/src/catalog.rs:700`, `crates/ud-core/src/catalog.rs:752`.
>
> A scratch upgrade from `d32e33c` to HEAD reproduced this:
>
> - Before: an owner-trusted `/bin/cat p2-version.txt` reads the synthetic home's file and produces `Verified`, version `1.2.3`.
> - After: the same probe runs from `/` and produces `Unknown`.
> - Its fingerprint, `probe_rev = 1`, and trust context remain identical. Opening the existing store still publishes the old observation as `Verified`.
>
> The cwd change therefore alters behavior without triggering the existing evidence-invalidation mechanism. Home-relative custom commands also retain authorization for their changed context.
>
> **Fix:** include cwd or a transport execution-contract revision in installed-probe fingerprints and custom-command trust binding. Invalidate affected evidence and require renewed trust where context changed. Add an upgrade test; document the absolute-path requirement rather than restoring unsafe cwd behavior.
>
> **P2-C2 — Important: pip still executes home-controlled modules despite cwd `/`.**
>
> Locations: `crates/ud-adapters/src/discovery.rs:52`, `crates/ud-core/src/templates.rs:1074`.
>
> Using a synthetic home containing `.local/lib/pythonX.Y/site-packages/pip.py`, both actual application paths executed that module:
>
> - `discover(PipList)` accepted its fabricated package/version.
> - `probe_installed(PipVersion)` accepted its fabricated `Version: 9.9.9`.
> - Both wrote a marker despite cwd `/` and the new flags.
>
> This is a residual P1-D2 execution path, not a regression caused by the flags. Those flags control pip behavior after Python has selected and imported the module.
>
> **Fix:** establish an isolated, reviewed interpreter/module-loading contract or use direct metadata extraction. Preserve legitimate user-package discovery without executing arbitrary user-site modules. Test user-site loading, startup hooks, writes and network attempts.
>
> **P2-C3 — Minor: the store reopen test intermittently fails under normal parallel execution.**
>
> Location: `crates/ud-store/tests/revisions.rs:290`.
>
> `existing_state_files_are_tightened_on_open` failed with `AlreadyRunning` in the first 0077 suite and once in twelve subsequent repetitions of the revisions suite. Three isolated runs passed.
>
> **Fix:** investigate concurrent process spawning and instance-lock lifetime; isolate the reopen assertion from unrelated child-process activity if that is the cause. Do not weaken production locking. I have not established this as a regression from the reviewed commits.
>
> Additional code conclusions:
>
> - `ObjectOnly` handles `IgnoredAny` and nested values correctly in the reproductions. Malformed skipped JSON fails; duplicate known fields—including null-first duplicates—fail with original evidence. Duplicate map keys retain the existing map semantics.
> - `cd / &&` round-tripped enrollment-style quoting and hostile-looking literal arguments under Bash and Dash. The exact SSH argv tests pass.
> - Enrollment uses the same transport wrapper, so an incompatible shell should fail its quoting check. Fish/csh were unavailable; their compatibility is **not verified**.
> - The fixed built-in probe argv inspected do not require home-relative file arguments. Custom probes can, as C1 demonstrates. Changing cwd also does not suppress remote-shell startup behavior.
>
> **Design findings**
>
> **P2-D1 — Important: "latest eligible" is not necessarily the version the unpinned command will install.**
>
> Location: `docs/DESIGN.md:529`.
>
> Suppose an approved custom updater installs unconstrained latest, while its record follows stable releases with `<2`. Approval freezes `1.9.0`; upstream subsequently adds `2.0.0`. Re-fetching the release list still yields **latest eligible `1.9.0`**, so the stated guard passes, but the updater installs `2.0.0`.
>
> This needs no race after the re-fetch. Strict verification detects the mismatch only after the installation and its effects.
>
> **Fix:** bind a pre-dispatch candidate check to the updater's actual source, channel and resolution behavior. Refuse a known candidate mismatch or an unassessable candidate under this policy. Add a test where eligible remains unchanged while the installer's candidate changes.
>
> **P2-D2 — Important: single-record safeguards do not cover multi-plugin or other collateral updates.**
>
> Locations: `docs/DESIGN.md:517`, `docs/DESIGN.md:574`, `docs/DESIGN.md:685`.
>
> A trusted harness command can update plugin A and plugin B. A's upstream remains at its approved target and A verifies successfully, while B changes without a frozen target or independent verification. The batch can appear successful.
>
> Coordination groups cover declared members, and quarantine covers declared resource keys. Neither discovers this missing scope. A supervision remedy with a different resource declaration can likewise miss an earlier quarantined resource.
>
> **Fix:** define the affected package/component set and canonical resource coverage before approval; freeze and verify all covered targets. Reject unbounded update-all commands under the per-item policy unless a separate, explicit broader-scope policy is designed. Test secondary-component changes and remedies conflicting with quarantine through another command/template.
>
> **P2-D3 — Important: the new upstream re-fetch lacks a frozen specification in the snapshot contract.**
>
> Locations: `docs/DESIGN.md:493`, `docs/DESIGN.md:529`, `docs/DESIGN.md:648`.
>
> Rendered plans freeze installed and verification probes, but do not specify a frozen upstream revalidation probe. The executor must now fetch "for that record" while being forbidden to reread the catalog or resolver.
>
> An implementation could therefore use an edited source, channel or constraint after approval.
>
> **Fix:** freeze and hash the upstream/candidate revalidation specification, including selection rules and adapter revision. Define its placement before each relevant dispatch and recheck Stop, expiry and delegation after its blocking I/O. Add catalog-edit and slow-revalidation race tests.
>
> **P2-D4 — Important: decision 13 still conflicts with normative gates, planned tests and public claims.**
>
> Locations:
>
> - `docs/REQUIREMENTS.md:25` still promises exact frozen versions and artifacts without the exception.
> - `docs/DESIGN.md:577` still permits OS approval only with `apt_install_debs`.
> - `docs/PLAN.md:835` retains unconditional pip/APT non-readiness tests.
> - `docs/PLAN.md:1320` says `apt_install_exact` stays non-ready.
> - `README.md:44` promises stopping if "anything changed," followed by exact versions/artifacts.
>
> **Fix:** propagate the already-authorized decision consistently. Make rejection tests conditional on missing safeguards. Distinguish byte-enforced steps from acknowledged unpinned execution, and state that version verification cannot establish artifact identity.
>
> The resolution window is disclosed in DESIGN 4.2, but that disclosure does not cover the deterministic candidate mismatch or collateral changes above.
>
> **P2-D5 — Minor: the staged read helper has no implementation/test allocation.**
>
> Locations: `docs/PLAN.md:1204`, `docs/PLAN.md:1297`.
>
> Task 20b depends on Task 22's staged read helper, but Task 22 specifies artifact staging, not the helper's implementation or filesystem-policy tests. Completing Task 22 as written would still leave remote file exploration unavailable.
>
> **Fix:** explicitly allocate the helper, protocol and remote confinement tests. Keep remote file reads refused until that work passes review.
>
> **Checks, limits and final state**
>
> - Offline, locked workspace suites with `-j 4`: **272 passed, 0 failed, 2 ignored** under both **0077** and **0022** on completed runs. The initial 0077 failure and repeated flake are reported above. Two reported passes are browser-gated early returns.
> - Workspace/all-target clippy with `-D warnings`, formatting and diff whitespace checks passed.
> - Nine independent scratch tests passed, plus the before/after store reproduction. Removing object enforcement failed both shape tests; removing the fixture cap failed its boundary test. Restored checks passed.
> - No external requests, SSH connections, inference, registry traffic, deployment or live migration. The suite ran local `ssh -G` configuration inspection only. No prohibited directories or real credential material were read.
> - Removed **2.56 GiB** of build output. Reproductions and logs remain in the P2 scratch directory.
> - Tracked-file checksums match the initial snapshot. Final `git status --porcelain=v1 --untracked-files=all` is empty; branch **main**; HEAD **`b0f4924a75f263b6157ccdeaae5362426aabb365`**.
>
> **Code verdict (`c70f264..HEAD`): changes required.**
> **Design verdict: changes required before Task 20a starts.**

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P2-C1 | The cwd change kept old evidence and trust | `ud_core::catalog::EXECUTION_CONTRACT` (`exec-v2 cwd=/ env=PATH,LANG,HOME`) is part of every installed probe's fingerprint and of `execution_context`, which custom-command trust is bound to. After an upgrade, the existing reconciliation sees a fingerprint from an older build, so earlier evidence is stale (the same path `registry_change_reconciled_on_open` exercises) and earlier custom-command trust reads `custom_trust_stale` until the owner confirms it again. The constant's comment requires a version bump for any future change to the contract. Custom commands must name files by absolute path; DESIGN 7.8 states that the working directory is `/`. | `execution_contract_is_bound_into_probe_spec_and_trust_context` (mutation: removing the contract from the fingerprint fails it). Trust fixtures updated to the new context; the M1-B test where trust from another context is stale still passes. | Resolved |
| P2-C2 | pip ran user-site code | `pip_version` and `pip_list` no longer run pip. They run `python3 -I -c <fixed code>`, which reads metadata with `importlib.metadata`. `-I` removes the working directory, `PYTHON*` variables and the user site (with its `usercustomize` and `.pth` processing) from start-up, and the code then adds the user site as a plain `sys.path` entry, so its `*.dist-info` metadata is read but nothing there is imported. User packages are still found and take precedence, as at run time. pip is no longer needed on the host. On the test VM, the new reads returned the same `requests 2.32.3` as `pip show`, from Debian's `dist-packages`. | `pip_version_reads_metadata_without_running_user_site_code`, `pip_list_reads_metadata_without_running_user_site_code`: a synthetic user site with a planted `pip.py`, `usercustomize.py` and a `.pth` hook; none runs, and `demo-pkg 1.2.3` is found. Red before; mutation: dropping `-I` fails it. Argv tests updated. | Resolved |
| P2-C3 | Flaky reopen test | The likely mechanism: `second_instance_refused_by_lock` in the same binary spawns a child, and between fork and exec the child holds copies of open descriptors, including a just-closed store's lock. The reopen now retries only `AlreadyRunning`, every 20 ms for up to 2 s. Production locking is unchanged. 40 local repetitions before the change did not reproduce it. | `existing_state_files_are_tightened_on_open` via `reopen()`. | Resolved (test isolation) |
| P2-D1 | "Latest eligible" is not what the updater installs | DESIGN 4.2, safeguard 3: every unpinned step needs a **candidate probe** that reports what the step itself would install now. It is by construction for exact-version argv; for `brew_upgrade`, `brew info --json=v2` on the same local state with auto-update off; for custom steps, an owner-trusted candidate command. Without one, the step is not approval-ready. Before dispatch, a candidate that differs from the target stops the item. | Task 9: `unpinned_step_without_candidate_probe_not_ready`. Task 11: `candidate_changed_while_eligible_unchanged_stops_item` (the `<2` scenario), `candidate_probe_failure_stops_item`. Task 22: `brew_candidate_probe_uses_local_state_without_auto_update`. | Design resolved |
| P2-D2 | Collateral updates | Safeguard 5: a **bounded effect set** (records, components and resource keys). Every member is in the batch with a frozen target (a new version, or *unchanged*) and is verified. A frozen before-and-after **collateral listing** of the affected manager must show no change outside the set, or the item is `verify_mismatch` and the batch `partial`. Commands that cannot be bounded ("update all") are not approval-ready. A remedy inherits the remedied item's resource keys (5.3), so an existing quarantine blocks it whatever command it uses. | Task 9: `unbounded_effect_set_not_ready`. Task 11: `collateral_change_outside_effect_set_is_mismatch`, `effect_set_member_verified_against_frozen_target`, `remedy_blocked_by_quarantine_on_original_resource`. | Design resolved |
| P2-D3 | Re-fetch not frozen | Safeguard 4: the snapshot freezes the **revalidation spec** (adapter, parameters, scheme, channel, constraint, adapter revision) and the candidate probe as rendered argv and parser. It runs after resource acquisition and preflight, immediately before the pre-dispatch decision transaction. That transaction runs after the blocking I/O, so it re-checks stop, expiry, delegation and the clock. The 4.4 snapshot text names these additions. | Task 10: `revalidation_spec_and_candidate_probe_frozen_in_snapshot`. Task 11: `catalog_edit_after_approval_does_not_change_revalidation`, `slow_revalidation_then_stop_or_expiry_dispatches_nothing`. | Design resolved |
| P2-D4 | Decision 13 not propagated | REQUIREMENTS: the original approval line is annotated as refined by decision 13, and the owner additions describe unpinned steps. DESIGN 4.3 item 4: OS entries via `apt_install_exact` are approval-ready only as unpinned steps. PLAN Task 9: non-readiness tests are now conditional on missing safeguards. PLAN Task 22: `apt_install_exact` is ready only as unpinned. README: byte-locked steps are distinguished from acknowledged unpinned steps, and "a version check confirms the version, not the exact files". DESIGN 4.2 says the same, and the decision-13 row lists all safeguards. | Doc review. | Resolved |
| P2-D5 | No allocation for the read helper | Task 22 now builds the **staged read helper**: a reviewed program, staged with a hash check, that lists and reads beneath an authorized root without following symlinks, with its own protocol and caps. Remote `list_dir` and `read_file` stay refused until it passes review. | Task 22: `helper_staged_with_hash_check`, `helper_refuses_path_outside_root`, `helper_refuses_symlink_components`, `helper_symlink_swap_race_refused`, `helper_caps_size_and_entries`, `helper_hash_mismatch_refuses_use`. | Design resolved |

**State after the responses:** 275 workspace tests pass (2 ignored helpers)
under umask 0022. Clippy and fmt are clean.

**Not verified:** login shells other than bash and dash (fish, csh) with
the `cd / &&` prefix. As the reviewer notes, the enrollment quoting probe
runs through the same wrapper, so an incompatible shell fails enrollment
instead of running commands unexpectedly.
