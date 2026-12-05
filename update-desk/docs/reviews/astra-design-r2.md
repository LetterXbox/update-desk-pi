# GPT-6 Astra design review R2 — findings and responses

- Review: GPT-6 Astra, independent design/plan review R2, 2026-10-22, a fresh
  review round given the original brief, the R1 findings, the author's
  responses and the author-raised items.
- Reviewed: head `a79719afac343ccbb0856a57d19a3f7cb994651c` against the R1
  head `15dca6c15db88cb94aa59e2deff896a6f16876af` (DESIGN, PLAN and mockup
  revision 2). Read-only; the reviewer reported the checkout unchanged.
- Verdict: **changes required before plan execution**. 8 Important findings
  (design blockers) and 5 Minor items, plus partial-resolution judgments on
  five R1 findings.
- Responses: Opus 5.5, in DESIGN revision 3, PLAN revision 3, mockup
  revision 3 and PI-COMPATIBILITY.md (same commit as this file).

Part 1 reproduces the review text, unchanged except that link targets were
rewritten from absolute local paths to repository-relative references with
the revision-2 line number, for example `DESIGN.md:803 (rev 2)`. Part 2 is the
response matrix. Part 3 lists items the author raised.

Status values: **resolved in design**, **resolved in plan**, **pending
validation** (a recorded Task 0b check must pass), **owner choice**,
**declined** (with reason). "Resolved" means resolved at the design level,
not implemented or tested; it is the author's claim until a later review
agrees.

---

## Part 1 — Review text (R2)

> **Changes required.** Reviewed head
> `a79719afac343ccbb0856a57d19a3f7cb994651c` against
> `15dca6c15db88cb94aa59e2deff896a6f16876af`.
>
> Revision 2 substantially improves R1, but several contracts still permit
> behavior contrary to the stated boundaries. This is a design/plan review,
> **not code, deployment, or update approval**.
>
> **R1 disposition**
>
> "Resolved" below means resolved at the design level, not implemented or
> tested.
>
> | R1 | Status | Assessment |
> |---|---|---|
> | I1 | **Resolved** | Mode-specific contracts, per-launch directories, exact 1.4.0 pin and offline policy are explicit in DESIGN §7.3 (DESIGN.md:803, rev 2). PLAN Task 0 (PLAN.md:139, rev 2) separates E1 from pending provider/lifecycle validation. |
> | I2 | **Partially resolved** | Prohibiting queueing is a valid resolution; uncertainty, subscribe-before-send and transport bounds are covered. Stop remains contradictory, and disabling retries does not establish the claimed request-count behavior. See findings 7–8. |
> | I3 | **Partially resolved** | Revision CAS, destination binding, session invalidation and stale-test handling are sound improvements in DESIGN §6.4 (DESIGN.md:639, rev 2). Redirect acceptance and the initial combined-save API remain unresolved. |
> | I4 | **Resolved, with clarification needed** | DESIGN §6.5 (DESIGN.md:658, rev 2) defines audited exposure, versioned operations and truthful failures; §9.4 (DESIGN.md:1039, rev 2) retains retired matchers through drain. Clarify encoded-form streaming bounds below. |
> | I5 | **Partially resolved** | Full destinations, context, probes and verification limits are now specified. The npm top-level-only guarantee is honestly disclosed. APT still permits artifact substitution, and remote artifact delivery is unspecified. |
> | I6 | **Partially resolved** | Claims, durable dispatch, request identity, expiry rechecks and delegation are covered in DESIGN §5 (DESIGN.md:478, rev 2). Persistent exclusion while a remote process may survive is missing. |
> | I7 | **Resolved** | DESIGN §3.5 (DESIGN.md:311, rev 2) defines start ordering, probe-revision eligibility, scope removal and clock handling. PLAN Task 2 (PLAN.md:235, rev 2) includes the relevant concurrency tests. |
> | I8 | **Partially resolved** | SSH destination validation, ambient-config exclusion, enrollment and custom-command trust are substantially improved. The generic `command_version` template still grants arbitrary executable capability. |
> | I9 | **Resolved** | Tasks 6–9 provide editors, discovery, scheduling and RenderedPlan production. Milestones are incremental; supervision is conditional; contract tests use real SQLite/process/HTTP boundaries. Remaining API inconsistencies are identified below. |
> | M10 | **Resolved** | DESIGN §12 (DESIGN.md:1114, rev 2) and Task 23 cover history, metadata, packages and runtime notices, with publication blocked pending owner decisions. |
> | M11 | **Resolved** | Source confirms disabled metadata-only selection, partial batch status, state-specific local checks and separate settings-save control. See mockup (mockup.html:131, rev 2). |
>
> **Important findings — design blockers**
>
> 1. **V3 permits the credential-boundary failure it is supposed to
>    detect.**
>    PLAN lines 168–173 (rev 2) prescribe only a notice and release-note
>    disclosure if Pi forwards a key across origins. That contradicts DESIGN
>    lines 63–64 (rev 2): a saved key must not reach an unconfirmed origin.
>    Furthermore, checking only `Authorization` does not cover every
>    provider credential header, including Anthropic-style `x-api-key`.
>
>    **Minimal fix:** make credential forwarding to an unapproved origin fail
>    the compatibility gate and disable the affected integration until
>    prevented. Inspect all credential-bearing headers in both compatible API
>    modes. A warning is not destination-specific authorization.
>
> 2. **The "bounded" executable template can perform writes without
>    custom-command trust.**
>    DESIGN lines 144–159 (rev 2) permit any syntactically valid executable
>    with `--version`, `-V` or `version`. For example,
>    `executable=/usr/bin/touch`, `flag=version` meets these rules and would
>    create a file named `version`. Parsing its output afterward cannot undo
>    the side effect. Assistant suggestions can name this template, and
>    subsequent assistant rechecks may execute it.
>
>    **Minimal fix:** use a vetted executable/argument capability registry
>    for built-in probes. Treat arbitrary executable paths as custom commands
>    requiring the same explicit trust and assistant-recheck exclusion. Add
>    this non-shell counterexample to the planned tests. This is static
>    reasoning; I did not execute it.
>
> 3. **Uncertain installers do not retain a defined persistent resource
>    exclusion.**
>    DESIGN lines 495–521 (rev 2) correctly say an SSH disconnect or lease
>    expiry does not prove process death. But resource acquisition has no
>    durable quarantine/recovery contract. A restarted server—or another
>    batch after the first becomes `partial`—can acquire the same
>    package-manager resource while the original remote process still runs.
>    An installed-version observation does not prove quiescence.
>
>    **Minimal fix:** persist resource ownership/quarantine with dispatch
>    state. Keep conflicting work blocked across restart, lease expiry and
>    transport loss until termination/quiescence is established or an
>    explicit recovery procedure resolves it. Extend Task 11's disconnect
>    test to attempt a second conflicting batch before the surviving
>    installer exits.
>
> 4. **APT remains approval-ready despite an acknowledged artifact
>    substitution window.**
>    DESIGN line 372 (rev 2) admits the index can change between preflight
>    and installation. Nevertheless, `index_checked` is selectable and the
>    snapshot claims authorization for exact artifacts. A valid new signed
>    index can name different bytes for the same version; validating against
>    that index does not enforce the approved hash.
>
>    **Minimal fix:** either make `index_checked` non-ready, or install a
>    frozen, verified package set through a mechanism that enforces those
>    bytes. Task 22 must test mutation *after preflight*, not merely a
>    changed index detected during preflight. This gap differs from npm's
>    explicitly limited top-level guarantee.
>
> 5. **The npm artifact plan has no remote-host staging contract.**
>    DESIGN §4.2 (DESIGN.md:369, rev 2) and PLAN Task 9 (PLAN.md:410, rev 2)
>    download into the server's `<state>/artifacts/` and render installation
>    from that path. On an SSH host, that file is not thereby present.
>    `Transport` offers command execution but no defined artifact
>    transfer/staging operation.
>
>    **Minimal fix:** restrict this updater to local hosts for the first
>    slice, or define remote transfer, private destination paths, remote
>    hash verification, frozen install paths and cleanup. Remote readiness
>    must depend on that capability.
>
> 6. **The promised atomic initial settings-and-key save has no matching
>    API.**
>    DESIGN line 591 (rev 2) and the mockup promise one combined revision.
>    Yet §6.8 (DESIGN.md:759, rev 2) exposes settings without a key and a key
>    operation without settings. A frontend cannot implement the advertised
>    atomic operation through either request.
>
>    **Minimal fix:** add one recent-authenticated, CAS-protected operation
>    carrying settings plus a write-only key, backed by the credential
>    journal. Keep separate replacement/deletion operations. Test that
>    concurrent first-save requests cannot expose an intermediate or mixed
>    revision.
>
> 7. **Retry-off does not establish "one owner message, one request" or
>    eliminate automatic recovery.**
>    DESIGN lines 824–831 (rev 2) and compatibility record A1 overstate the
>    effect of `retry.enabled:false`. Installed Pi documents
>    `compaction.enabled:true` by default. Its `_checkCompaction`
>    implementation (Pi `pi-coding-agent/dist/core/agent-session.js:2391`)
>    independently performs overflow/length recovery and can continue the
>    turn. Ordinary assistant tool use also requires multiple provider calls.
>
>    **Minimal fix:** distinguish one submitted prompt, legitimate tool
>    continuations, transient retries, and compaction/recovery requests.
>    Disable automatic compaction/recovery where the contract requires
>    it—especially the one-request connection test—and validate
>    overflow/length cases in addition to 500/429. Rewrite the assistant
>    billing wording to describe a potentially multi-request run.
>
> 8. **Assistant Stop both "touches no batch" and revokes delegation.**
>    DESIGN lines 948–953 (rev 2) say Stop only aborts the assistant and does
>    not touch batches, then say stopping the assistant revokes delegation.
>    §5.3 (DESIGN.md:538, rev 2) makes revocation mark remaining items
>    `not_started`. Task 19's `assistant_stop_does_not_touch_batches`
>    therefore conflicts with the supervised branch. The ordinary Stop path
>    also lacks a deadline if `agent_settled` never arrives.
>
>    **Minimal fix:** specify whether panel Stop ends the session or merely
>    aborts the current turn; define the supervised-batch consequence
>    consistently. Preserve any already-dispatched step, prevent later
>    delegated dispatch if revoking, and provide a bounded abort-to-shutdown
>    fallback. Update the test name and conditional assertions.
>
> **Minor findings and consistency corrections**
>
> - **Encoded secret streaming:** DESIGN lines 1045–1057 (rev 2) must define
>   the holdback length over the longest *encoded match*, not just the
>   plaintext key. Specify safe flush boundaries and test
>   escaped/percent/base64 forms split at every position. Raw split-key and
>   whole escaped-body tests do not establish their combination.
> - **Setup-link history:** DESIGN lines 1008–1016 (rev 2) prevent the
>   fragment from reaching HTTP logs but do not remove it from local browser
>   history. Add immediate `history.replaceState` cleanup and a test. The
>   owner choice remains open.
> - **Wire/type consistency:** the command allowlist excludes all other
>   records while Task 15 requires `extension_ui_response` cancellation. Pi
>   documents that as a distinct wire-record type; explicitly permit only
>   the constrained cancellation response. Also reconcile the snapshot
>   example's missing `HOME` and item-level template revision with §4.1,
>   and its missing observation `scope_rev` field with §3.5.
> - **Owner-choice and mockup wording:** Task 5 says to implement the
>   recommended setup link "until chosen," while the plan introduction
>   requires choices to be answered or deferred. State that implementing a
>   provisional default requires an explicit deferral permitting it. The
>   mockup lacks the proposed running/Stop state and shows a historical pip
>   update despite pip being non-ready; use an enforceable-method example or
>   explain the historical method.
>
> **Evidence and response-matrix fidelity**
>
> The saved E1 outputs support the documented startup observations:
>
> - All six recorded runs exited 0 and returned successful
>   `get_state`/`get_commands` responses.
> - A/B/D/F recorded the two expected tools; E recorded only `ud_probe`; C
>   had no handshake.
> - F contains the documented unknown-model warning and returned model.
> - Run network logs are absent; the positive-control log contains `fetch`
>   and `connect` entries.
> - The saved harness uses `env -i`, fresh directories and `unshare -rn`;
>   inspected `home`/`cwd` directories are empty.
>
> These are consistent with E1's deliberately narrow claims. They do **not**
> independently prove every historical invocation, absence of all possible
> network mechanisms, or provider behavior. I did not rerun E1 or inspect
> auth-file contents. The default-environment `pi --version` exception is
> disclosed rather than hidden.
>
> Part 1 includes all eleven findings, the wildcard correction, owner
> choices and review limits supplied in the brief. I have no separate
> original R1 transcript with which to certify byte-for-byte reproduction.
> The response matrix records all findings and pending validations, but its
> blanket "addressed" statuses overstate closure for the partial items
> above. Its headed-Chromium claim is repeated in the commit message; I did
> not independently verify that prior browser run.
>
> Task ordering is materially improved and the explicitly numbered
> dependencies point backward. The remaining inconsistencies are
> principally the combined-save API, Stop behavior, constrained UI-response
> record, snapshot fields and request-count claims—not the old Task 12→13
> dependency defect.
>
> **Checks, limits and checkout**
>
> Read the requested repository documents, mockup source, revision changes,
> saved synthetic E1 outputs/harness, and relevant installed Pi
> documentation/source. `git diff --check 15dca6c a79719a` produced no
> errors. Final `git status --porcelain=v1` was empty; HEAD remained exactly
> `a79719afac343ccbb0856a57d19a3f7cb994651c`; no remote was listed.
>
> No repository files or scratch files were created or changed. No agents,
> Pi executions, model requests, credentials, real SSH, browser sessions,
> deployments, upgrades or publication were used. Mockup layout, contrast
> and keyboard behavior remain unvalidated. I decline to judge hostile
> same-UID isolation, enterprise multi-user controls, actual provider
> interoperability or real updater behavior.
>
> **Verdict: changes required before plan execution.** The five owner
> choices remain open; none was selected by this review.

---

## Part 2 — Response matrix

References are to revision 3 unless marked otherwise. All findings were
checked before revising: findings 2, 4 and 5 by reading the design text, and
finding 7 against installed Pi 1.4.0 (`docs/settings.md` lists
`compaction.enabled: true` by default; `_checkCompaction` in
`dist/core/agent-session.js` returns early when compaction is disabled,
otherwise it runs threshold compaction and one overflow/length
compact-and-retry). No finding is disputed.

| # | Finding | Response | Where | Status |
|---|---|---|---|---|
| 1 | V3 only warns on cross-origin key forwarding; checks only `Authorization` | A key reaching any origin other than the bound one **fails the gate for that API mode**, which stays disabled. V3 runs per API mode (`openai-completions`, `openai-responses`, `anthropic-messages`), for 301/302/307/308, and searches every header, the URL and the body for the synthetic key in raw, `Bearer`, base64 and percent-encoded forms. Until V3 has run, the assistant is disabled for every mode. Startup step 0 refuses a mode without a recorded pass. | DESIGN 1 (anti-goal), 6.3, 7.3; PLAN Task 0b V3, exit criterion, Task 17 | Resolved in design and plan; Pi behaviour **pending validation** (V3) |
| 2 | `command_version` lets any executable run (`touch version`) | The generic executable-plus-flag template is gone. Built-in probes use `registry_version { program }` against a shipped, reviewed **probe registry** (`templates/probes.toml`): exact version argv, parser and a side-effect note per program. Owner-entered paths must have the registry program's basename; assistant suggestions may name only a registry program by bare name. Anything else needs an owner-trusted custom command, which assistant re-checks never run. | DESIGN 3.1; PLAN Task 1 (`registry_version_rejects_touch_version_counterexample`), Task 7 | Resolved in design and plan |
| 3 | No durable exclusion while an uncertain installer may still run | `resource_holds` rows are written in the claim transaction. On `uncertain` they become `quarantined`, which survives restart, terminal batch states and new approvals. A version observation never lifts it. Lifting is an owner action with recent authentication, after a built-in quiescence probe where one exists, or an owner attestation recorded as a claim. | DESIGN 5.2; PLAN Task 11 (`second_batch_blocked_while_surviving_installer_runs`, `quarantine_survives_restart_and_partial_batch`, `version_observation_does_not_lift_quarantine`), Task 12 | Resolved in design and plan |
| 4 | APT `index_checked` approval-ready despite substitution after preflight | `index_checked` is **never approval-ready**; OS entries are inventory and evidence only in v1. M6 adds `apt_install_debs`: download the exact `.deb` set at render, hash, stage on the host and install those files (`enforced_top_level`). Task 22 tests mutation of index and repository *after preflight*. | DESIGN 3.3, 4.2, 4.3; PLAN Task 9 (`apt_index_checked_not_ready`), Task 22 | Resolved in design and plan |
| 5 | No remote staging for server-side npm artifacts | v1 restricts artifact templates to local hosts (SSH rows show *Remote artifact staging not available yet*). Remote staging is a built-in transport operation (private dir, stdin transfer, remote hash check with a registry hashing program, atomic rename to the frozen path, cleanup), delivered in M6; remote readiness depends on it. | DESIGN 3.3, 4.2; PLAN Task 9 (`npm_on_ssh_host_not_ready`), Task 22 | Resolved in design and plan |
| 6 | Combined first save has no API | `POST /api/settings/assistant/configure` carries settings and a write-only key and creates one revision through the credential journal, with recent auth and CAS. Separate replace/delete remain. | DESIGN 6.1, 6.8; PLAN Task 14 (`configure_is_atomic_settings_and_key`, `concurrent_first_configure_one_wins_no_mixed_revision`) | Resolved in design and plan |
| 7 | Retry-off does not make runs one request; compaction recovery remains | The design now separates requests: an assistant run makes one request per model turn (first prompt plus each tool continuation), disclosed as *A reply can take several requests* with the count shown afterwards. Pi's automatic extra requests are off in both modes: agent retry (`retry.enabled: false`), threshold compaction **and** overflow/length recovery (`compaction.enabled: false`), and prompt-cache warming (`cacheWarming: "off"`, author-raised A6). A full context ends the run with `context_full` and offers **New conversation**. The connection test, with no tools, is one request. V6 tests 500, 429, overflow, length, a long stream for cache warming, and a tool turn. | DESIGN 6.7, 7.3, 7.7; PLAN Task 0b V6, Tasks 17, 18, 19; PI-COMPATIBILITY | Resolved in design and plan; Pi behaviour **pending validation** (V6) |
| 8 | Assistant Stop contradicts delegation revocation; no deadline | Panel **Stop** ends the current run, not the session: `abort`, then up to 15 s for `agent_settled`, then the shutdown sequence if it never arrives. Without supervision it affects no batch. With supervision, Stop on a bound batch revokes the delegation: a dispatched step is never interrupted, and no later step is dispatched. **End session** also revokes. | DESIGN 5.3, 7.6, 11; PLAN Task 15 (`stop_without_settled_shuts_down_after_15s`), Task 19 (`stop_run_keeps_session_idle`, `stop_without_supervision_affects_no_batch`), Task 21 (`assistant_stop_revokes_bound_delegation_keeps_dispatched_step`) | Resolved in design and plan |
| m1 | Encoded-form streaming holdback | Holdback is the longest **encoded** form length − 1 over active and retired matchers, with character-boundary flushes, a re-scanned tail, and immediate growth when a key is saved. Every encoded form is tested split at every position. | DESIGN 9.4; PLAN Task 13 (`redacts_every_encoded_form_split_at_every_position`) | Resolved in design and plan |
| m2 | Setup fragment left in local history | The setup page reads the fragment and calls `history.replaceState` before any request; a headless-browser test is **planned** (PLAN Task 5), not run, since no application exists. *(Corrected in revision 4 after R3 finding C; the revision-3 text said "tested in a headless browser", which overclaimed.)* Owner choice 2 is still open. | DESIGN 9.1; PLAN Task 5 | Resolved in design and plan |
| m3 | `extension_ui_response` versus the allowlist; snapshot fields | The outgoing allowlist names the one permitted non-command record, `{"type":"extension_ui_response","id","cancelled":true}`, only for a pending dialog `id`, never with `value`/`confirmed` (`Outgoing::UiCancel`). The snapshot example now has `HOME` in env and item-level `templates` with revisions and the probe-registry revision; observations carry `scope_rev`. | DESIGN 3.2, 4.4, 7.5; PLAN Task 15 | Resolved in design and plan |
| m4 | Provisional owner-choice defaults | DESIGN 13 and the PLAN header require an explicit owner deferral permitting a provisional default; Task 5 waits otherwise. | DESIGN 13; PLAN header, Task 5 | Resolved in design and plan |
| m5 | Mockup lacks running/Stop; historical pip update | Mockup revision 3 adds an Idle/Running toggle (Send disabled, Stop shown, request count, **End session**). The Batches example uses two local npm items; Monitoring shows `registry_version`; Batches shows a quarantine banner with **Check quiescence** and **Lift quarantine…**; the provider is a compatible endpoint, so the visible base URL and bound origin agree; "Who runs it" is plain text. Checked in headed Chromium on the VNC display: running state disables Send, Stop is shown and keyboard-focusable, Stop returns to idle, no console errors. | mockup.html | Resolved (mockup) |

### R1 items judged partially resolved by R2

| R1 | R2 gap | Closed by |
|---|---|---|
| I2 | Stop contradictions; request-count claim | Findings 7 and 8 above |
| I3 | Redirect acceptance; combined-save API | Findings 1 and 6 |
| I5 | APT substitution; remote artifact delivery | Findings 4 and 5 |
| I6 | Persistent exclusion for surviving installers | Finding 3 |
| I8 | Generic executable template | Finding 2 |
| I4 | Encoded-form streaming bounds | m1 |

The R1 matrix keeps its original statuses, with a note pointing here, so the
record shows what was claimed at each round.

### Matrix fidelity remarks

R2 could not certify the R1 reproduction byte for byte. The R1 text was
transcribed from the reviewer's delivered result; this R2 text was
transcribed the same way. R2 also noted it did not independently verify the
earlier headed-Chromium run; this round's run is described in m5 and is
likewise the author's report.

### Owner choices

Unchanged and not applied: (1) license, (2) first-run setup link, (3) key
hint, (4) Pi distribution, (5) supervision. Recommendations are in DESIGN 13.
No review round has selected any of them.

### Declined to judge (by the reviewer)

Hostile same-UID isolation, enterprise multi-user controls, actual provider
interoperability and real updater behaviour: unchanged accepted boundaries
or future validation.

---

## Part 3 — Items raised by the author during revision 3

| # | Item | Resolution |
|---|---|---|
| A6 | Pi's `cacheWarming` defaults to `"streaming"` and can send cache-refresh requests to the provider during runs (Pi `docs/settings.md`). R2 finding 7 did not list it. | `cacheWarming: "off"` in both modes (DESIGN 7.3); V6 includes a long stream to detect any warming request. |
| A7 | With compaction disabled and no session persistence, a long conversation eventually fills the model's context. | The run ends with `context_full` and the panel offers **New conversation** (DESIGN 7.3); Task 19 test `context_full_offers_new_conversation`. |
