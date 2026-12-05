# GPT-6 Astra design review R1 — findings and responses

- Review: GPT-6 Astra, independent design/plan review R1, 2026-10-22.
- Reviewed: head `15dca6c15db88cb94aa59e2deff896a6f16876af` against base
  `cf87c05` (DESIGN, PLAN and mockup revision 1). Read-only; no application
  existed.
- Verdict: **changes required before plan execution**; ready for owner design
  discussion. 0 Critical, 9 Important, 2 Minor.
- Responses: Opus 5.5, in DESIGN revision 2, PLAN revision 2, mockup
  revision 2 and PI-COMPATIBILITY.md (same commit as this file).

Part 1 reproduces the review text. It is unchanged except that link targets
were rewritten from absolute local paths to repository-relative references
(`DESIGN.md:499 (rev 1)`) and Pi package-relative paths, because this
repository must not carry machine paths. Line numbers refer to revision 1.
Part 2 is the response matrix. Part 3 lists items the author raised.

**Later review (R2).** GPT-6 Astra's R2 review of these responses judged I1,
I7, I9, M10 and M11 resolved, I4 resolved with a clarification, and I2, I3,
I5, I6 and I8 only partially resolved. The statuses below are the author's
R1-time claims and are kept as written; see
[astra-design-r2.md](astra-design-r2.md) for R2's assessment and the
revision-3 responses.

Status values: **addressed (design)**, **addressed (plan)**, **pending
validation** (a recorded Task 0b check must pass before dependent work),
**owner choice**, **declined** (with reason). Nothing here claims an
implementation or a test that has not run.

---

## Part 1 — Review text (R1)

> I'll review the design and 17-task plan against the requirements and
> installed Pi interfaces, without changing files or accessing credentials.
>
> The design separates owner approval from assistant tools well. I'm checking
> the launch profile and credential handling against Pi 1.4.0; those
> contracts need to be settled before the implementation relies on them.
>
> Pi's documented tool selector requires exact names, so `--tools ud_*` will
> not select the proposed tools. The other checked launch flags, `$UD_API_KEY`
> reference, and extension tool-list API are supported. I also found a
> cancellation mismatch: Pi's `abort` can continue queued prompts, but the
> proposed allowlist excludes `clear_queue`.
>
> The remaining review focuses on execution and settings races: duplicate
> step requests, expiry during slow validation, credential replacement during
> active requests, and stale results overwriting newer failures.
>
> Correction to the tool-selector finding: Pi's docs are ambiguous there. Its
> installed source confirms that plain allowlists support wildcards, so
> `--tools ud_*` is valid. The exact-name restriction applies to
> `+name`/`-name` modifiers. I'll exclude that from the findings; the
> queued-prompt cancellation issue is confirmed.

> **Changes required before plan execution.** The proposal is suitable for
> owner discussion, but several security and correctness contracts need
> revision first. This is a design/plan verdict, not code or deployment
> approval.
>
> Reviewed head: `15dca6c15db88cb94aa59e2deff896a6f16876af`, against base
> `cf87c05`. The checkout remained clean and unchanged; no remote is
> configured.
>
> **Strengths**
>
> - Owner approval, assistant proposals, execution and independent
>   verification are clearly separated.
> - GUI credential setup covers save/replace/delete, masked status, local
>   checks and explicitly billable tests.
> - Offline usefulness, unset scope/schedule, synthetic catalogs and
>   private/public separation are explicit.
> - The RPC approach is feasible. Installed Pi 1.4.0 supports the proposed
>   resource-disabling flags, explicit extension loading, `$UD_API_KEY`
>   interpolation, `getActiveTools()` and `agent_settled`.
> - The self-review fixes improve the startup handshake and socket lifecycle.
>   Plain `--tools ud_*` **is supported by the installed source**; the
>   exact-name restriction concerns tool-selection modifiers.
>
> **Critical**
>
> None classified as Critical in this documentation-only review. The
> following Important findings include blockers to implementing the claimed
> boundaries safely.
>
> **Important — design blockers**
>
> 1. **The two launch modes need different startup contracts, and passive
>    startup is not yet assured.**
>    References: DESIGN.md:499 (rev 1), PLAN.md:340 (rev 1).
>
>    The capability probe requires an extension handshake, while connection
>    tests deliberately load no extension. Applied uniformly, that probe
>    rejects every connection test. Shared `pi-agent/` regeneration also
>    permits an assistant launch and connection-test launch to overwrite each
>    other's configuration.
>
>    Moreover, installed Pi starts a background catalog refresh in RPC mode
>    unless offline mode is enabled; clearing telemetry/version-check
>    variables does not suppress that refresh. See Pi
>    `pi-coding-agent/dist/main.js:765`.
>
>    **Minimal fix:** define mode-specific probes, per-launch immutable
>    directories, and a verified offline launch policy. Require a keyless,
>    inference-free integration test using the actual pinned Pi—not merely
>    fake handshakes—to validate flags, imports, active tools, startup failure
>    and absence of unintended network activity. Move this compatibility gate
>    ahead of implementation that depends on it. A tested 1.4.0 installation
>    is not evidence for every future 1.4.x patch.
>
> 2. **Cancellation can allow queued model work to continue.**
>    References: DESIGN.md:565 (rev 1), PLAN.md:314 (rev 1).
>
>    Streaming prompts are allowed, but the lifecycle only describes `started`
>    and `handled`; it omits `queued`. Pi explicitly documents that `abort`
>    continues queued messages unless `clear_queue` is sent first. The command
>    allowlist excludes `clear_queue`. See Pi
>    `pi-coding-agent/docs/rpc-commands.md:128`.
>
>    **Minimal fix:** either prohibit queuing in v1 or support queue clearing
>    and define Stop precisely. Separate stopping the assistant from stopping
>    an already-running approved executor step. Specify uncertain prompt
>    acceptance after response timeout, no blind prompt replay, event
>    subscription before sending, maximum JSONL record/queue sizes, and
>    slow/disconnected SSE-consumer behavior. Test queued cancellation,
>    completion before command response, oversized records and blocked
>    consumers.
>
> 3. **Credentials are not bound to a complete configuration generation.**
>    References: DESIGN.md:338 (rev 1), DESIGN.md:433 (rev 1), PLAN.md:291
>    (rev 1).
>
>    Provider/model/base URL and key are separate writes, with recent
>    authentication specified only for key changes. Changing the endpoint can
>    therefore redirect a retained credential without the same confirmation
>    required to replace it. Concurrent writes can pair the wrong endpoint
>    with a key. Configuration changes other than key replacement also lack
>    explicit session invalidation.
>
>    Optional built-in-provider URL overrides have no defined implementation
>    path: `models.json` is generated "only for compatible endpoints,"
>    although Pi documents built-in-provider overrides through that file.
>
>    **Minimal fix:** define a configuration revision binding provider,
>    canonical endpoint, model and credential revision. Require explicit
>    confirmation/recent authentication for credential destination changes;
>    never silently carry credentials to another provider/origin. Launch and
>    test against one immutable revision, and publish results only if it
>    remains current. Specify redirect behavior, loopback validation, path
>    handling and fixed-provider override support. Test concurrent saves,
>    endpoint changes, redirects and stale test completion.
>
> 4. **Secret lifecycle and redaction contracts are internally
>    inconsistent.**
>    References: DESIGN.md:399 (rev 1), DESIGN.md:648 (rev 1), PLAN.md:270
>    (rev 1).
>
>    Restricting every `expose_secret()` call to launch code conflicts with
>    writing secrets to keyring/files and exact-value redaction. A source grep
>    cannot establish that boundary.
>
>    Rebuilding the redactor solely from currently saved secrets drops
>    protection for a replaced/deleted key while an old child or test can
>    still emit it. Redacting individual SSE/log chunks also misses a secret
>    split across chunks. Storage/database partial failures and
>    keyring-unavailable versus key-not-found behavior are unspecified.
>
>    **Minimal fix:** allow narrowly audited exposure in storage, launch and
>    redaction code. Retain retired-key redaction until affected producers
>    and buffers are drained; use stream-safe redaction or buffer complete
>    messages. Define versioned replacement/deletion with truthful status on
>    partial failure and no silent backend switching. Test split secrets,
>    escaped error bodies, late old-key output and failures between
>    secret-store and database updates.
>
> 5. **The snapshot does not yet freeze everything execution actually
>    depends on.**
>    References: DESIGN.md:237 (rev 1), DESIGN.md:287 (rev 1), PLAN.md:200
>    (rev 1).
>
>    The example freezes a host ID and argv, but not its resolved transport
>    destination, executable/path context or full verification probe.
>    Execution rereads "the record's probe," allowing catalog edits to change
>    preflight or verification after approval.
>
>    The example records artifact integrity but runs `npm install …@version`;
>    that command does not bind execution to the recorded integrity value.
>    Re-resolving immediately beforehand still leaves a resolve/install race
>    and does not freeze transitive package effects.
>
>    **Minimal fix:** freeze or revision-bind host identity, execution
>    context, probe/path, artifact enforcement and adapter version. Define
>    each updater's actual guarantee; deny production readiness where it
>    cannot enforce the advertised snapshot. Verification should say what was
>    observed—version/path—not imply artifact identity, service health or
>    successful backup restoration without separate evidence. Test
>    catalog/host mutation and changed artifact bytes under the same version.
>
> 6. **Executor ownership, retries and uncertain remote outcomes need a
>    state-machine contract.**
>    References: DESIGN.md:304 (rev 1), DESIGN.md:545 (rev 1), PLAN.md:222
>    (rev 1).
>
>    `AlreadyRunning` names an error but does not define atomic ownership.
>    `ud_step_next(batch_id)` has no request identity: a lost response
>    followed by retry can advance another step. Different batches can contend
>    for the same package manager. Assistant delegation is batch-wide, with no
>    stated session binding or revocation semantics.
>
>    Expiry tests cover an already-expired clock, not expiry during blocking
>    preflight or lock acquisition. An SSH disconnect does not prove the
>    remote installer stopped.
>
>    **Minimal fix:** specify transactional step claiming, session/request
>    idempotency, durable dispatch/uncertain states and host/package-resource
>    exclusion. A lease expiry must not permit another installer while the
>    previous process may still run. Recheck expiry and authorization
>    immediately before dispatch after blocking validation; define
>    backward-clock handling. Stop/revoke must prevent subsequent dispatch.
>    Test duplicate concurrent calls, lost responses, expiry during preflight,
>    conflicting batches and remote completion after disconnect.
>
> 7. **Evidence publication can regress to stale success.**
>    References: DESIGN.md:167 (rev 1), PLAN.md:142 (rev 1).
>
>    Append-only observations plus `latest(record_id, axis)` do not define
>    ordering across overlapping runs. An older slow success can finish after
>    a newer failure and become authoritative. Catalog/scope changes during
>    checks are likewise unbound.
>
>    **Minimal fix:** assign check generations tied to catalog/scope
>    revisions; retain all observations but publish only eligible
>    generations. Newer failures must supersede earlier successes. Capture
>    decision time after blocking work and define future timestamps/clock
>    rollback. Test slow-old-success/new-fast-failure, reverse completion and
>    catalog edits during a check.
>
> 8. **"Read-only discovery" and SSH confinement need an explicit capability
>    boundary.**
>    References: DESIGN.md:133 (rev 1), DESIGN.md:541 (rev 1), PLAN.md:168
>    (rev 1).
>
>    An argv array is not inherently read-only: `["sh","-c",…]` is still
>    executable authority. Thus "only the executor changes a host" cannot hold
>    for arbitrary catalog probes. Shell quoting alone also does not define
>    SSH destination-option safety, host-key verification, ambient SSH
>    configuration or noninteractive privilege escalation.
>
>    **Minimal fix:** distinguish built-in bounded probes from explicitly
>    owner-trusted custom commands. Assistant suggestions must not gain
>    command authority merely by becoming catalog data. Validate SSH
>    destinations, define host-key enrollment and effective identity/config
>    handling, and document that remote credentials confer account
>    capabilities—not a remote sandbox. Test malicious argv/destinations and
>    refusal before approval. This concerns ordinary input mistakes and model
>    suggestions, not hostile same-UID processes.
>
> **Important — plan completeness**
>
> 9. **Several promised product paths have no concrete implementation
>    task.**
>    References: PLAN.md:162 (rev 1), PLAN.md:200 (rev 1), PLAN.md:245
>    (rev 1).
>
>    Task 6 consumes `RenderedPlan`, but no task clearly produces artifact
>    resolution and update-plan rendering. Schedule storage exists without a
>    scheduler/DST/missed-run policy. GUI catalog/host editing, suggestion
>    acceptance and scope/schedule mutation flows are not sufficiently
>    assigned. Task 12 depends on Task 13 despite mandatory sequential
>    execution.
>
>    **Minimal fix:** add explicit deliverables and dependency order. Prefer
>    an incremental first slice: offline inventory, one production updater,
>    approval/verification, GUI credentials, then assistant proposals. Treat
>    supervised execution as conditional on the owner's choice. Keep fixture
>    tests, but add isolated real subprocess/SQLite/HTTP contract tests; fake
>    transports alone cannot validate these boundaries.
>
> **Minor / release-only**
>
> 10. **Release privacy preparation is incomplete.**
>     PLAN.md:450 (rev 1) proposes a patch-text scan, but privacy review must
>     cover commit metadata and generated/package contents too.
>     Requirements/AGENTS contain private-conversation provenance and
>     account-routing labels; Git commits contain a personal email address.
>     These are **publication blockers**, not reasons to block local design
>     work. Sanitize the eventual public history/package without copying
>     private catalogs. Include Node/Pi/extension notices, not only Cargo
>     dependencies.
>
> 11. **Mockup states need alignment.**
>     mockup.html:131 (rev 1) makes metadata-only evidence selectable;
>     line 160 labels a batch completed despite a verification mismatch. The
>     local-check message still claims a readable key in the unconfigured
>     state, and no distinct settings-save action is shown for changing
>     model/base URL without replacing the key. Correct these examples before
>     implementation treats them as acceptance criteria.
>
> **Unresolved owner choices**
>
> All five remain choices, not approvals:
>
> - MIT OR Apache-2.0 is a reasonable proposal, subject to notices review.
> - A single-use setup link is preferable to first-visitor ownership; define
>   expiry, atomic consumption and removal from browser history.
> - Fingerprint versus last four characters is mainly a usability/privacy
>   tradeoff.
> - Owner-installed Pi keeps packaging smaller, but adds onboarding friction
>   and requires precise compatibility checks.
> - Read/propose-only assistant v1 reduces execution complexity; supervised
>   execution should remain a separately accepted phase.
>
> **Checks and limits**
>
> Read AGENTS/CLAUDE, requirements, all three changed artifacts, the
> diff/history, installed Pi RPC/SDK documentation and relevant
> implementation source. No files, agents, credentials, inference,
> deployment, upgrades or publication were used. The mockup received source
> review only; visual layout, keyboard behavior and contrast remain
> unvalidated.
>
> Declined to judge: hostile same-UID isolation, enterprise multi-user
> controls, actual provider interoperability and real updater
> behavior—respectively accepted/out-of-scope boundaries or future
> implementation validation. No application exists to test.
>
> **Verdict: ready for owner design discussion; changes required before
> executing the 17-task plan.**

---

## Part 2 — Response matrix

References are to revision 2 unless marked otherwise.

### I1 — Startup contracts, launch directories, offline policy, real-Pi gate

**Response.** Agreed with every part.

- Mode-specific startup contracts: DESIGN 7.3 table. The assistant mode waits
  up to 10 s for the extension handshake and requires the exact `ud_*` set.
  Connection-test mode loads no extension and does not wait for a handshake.
- Per-launch immutable directories: DESIGN 7.3, `pi-launch/<launch_id>/`
  with `agent/`, `home/`, `cwd/`, `append.md`, written once before spawn and
  deleted after drain. Pi itself writes `auth.json` and `models-store.json`
  (observed); the contract checks `auth.json` holds no credential.
- Offline: `--offline` and `PI_OFFLINE=1` in both modes (DESIGN 7.3). The
  assistant stays disabled with *Pi offline mode not validated* until a
  provider request is shown to work under it. The flag is not silently
  dropped.
- Real-Pi gate first: PLAN Task 0, before every task that depends on Pi
  (M4 begins only after 0b's exit criterion). **0a was actually run**
  (PI-COMPATIBILITY E1, six runs, keyless, network namespace, empty profile,
  network logger with a positive control). It confirmed the flags, both
  import styles, the `ud_*` plain pattern (including that a non-matching
  extension tool is not exposed), the handshake, and conn-test startup without
  an extension. It made no provider request.
- Version pinning: `SUPPORTED_PI_VERSIONS = ["1.4.0"]`; 1.4.1 is refused until
  the gate is repeated (DESIGN 7.1, PLAN Task 17 test
  `unsupported_pi_version_disables_assistant`).

**Status.** Addressed (design, plan). Offline-with-provider, redirect,
`get_available_models` and startup-failure classes are **pending validation**
(PLAN Task 0b V1–V9).

**Note on the evidence.** E1 run D (no `--offline`) saw no network attempt in
its 6-second window. That neither confirms nor contradicts the background
refresh Astra cites in `dist/main.js:765`; the design does not rely on the
absence of a refresh and passes `--offline` regardless.

### I2 — Queue, Stop, uncertainty, bounds

**Response.** Agreed. **v1 prohibits queueing** (designer's call; DESIGN 7.6).
Prompts are sent without `streamingBehavior`; Send is disabled and the server
returns 409 while a run is active; `disposition: "queued"` or a non-empty
`queue_update` stops the child. `clear_queue` therefore stays off the
allowlist, and the reasoning plus the rejected alternative (followUp queue +
`clear_queue` then `abort`) are recorded in DESIGN 7.6.

- Assistant Stop versus executor: Assistant Stop sends `abort` and touches no
  batch; batch Stop is a separate owner control that prevents later dispatch
  (DESIGN 5.2, 7.6).
- Uncertain acceptance: 15 s without a `prompt` response → `uncertain`, no
  re-send, `abort`, shutdown, *may or may not have been processed* (DESIGN
  7.6). Pi's agent-level retry is also disabled so Pi does not replay on its
  own (Part 3, A1).
- Subscribe before send; events before the response are buffered and
  attributed (DESIGN 7.5–7.6).
- Bounds: 4 MiB per stdout record, 256 KiB stderr, 15 s write deadline; SSE
  per-connection queue of 256 events or 1 MiB with disconnect and transcript
  reload; the Pi reader is never blocked by a browser (DESIGN 7.5–7.6).
- Tests: PLAN Task 15 (`queued_disposition_stops_session`,
  `events_before_prompt_response_attributed`, `oversized_record_kills_with_class`,
  `prompt_response_timeout_is_uncertain_no_resend`), Task 19
  (`blocked_sse_consumer_disconnected_reader_not_blocked`), plus real-Pi tests
  against the loopback provider.

**Status.** Addressed (design, plan). Real Pi lifecycle event names are
**pending validation** (Task 0b V5).

### I3 — Configuration revisions and credential destinations

**Response.** Agreed.

- One immutable configuration revision binds provider, canonical base URL,
  origin, model and credential version; the current pointer moves by
  compare-and-set with `expected_rev`, and stale writes get 409 (DESIGN 6.4).
- Destination change: **Save settings** never touches the key; a provider or
  origin change asks *Use the saved key with {new origin}?* — **Use it**
  needs recent authentication, or **Detach key**. A key is never carried
  silently (DESIGN 6.1, 9.1). Credentials record `bound_provider` and
  `bound_origin`, and launch refuses a mismatch.
- Every new revision stops running sessions and revokes delegation; launches
  and tests read one revision and publish a test result as current only if
  that revision is still current (DESIGN 6.4, 6.7).
- Endpoint rules: HTTPS; HTTP only for loopback literals, not `localhost`;
  canonicalization and path rules; origin binding (DESIGN 6.3).
- Built-in provider overrides go through Pi's documented `models.json`
  `providers.<builtin-id>.baseUrl` (DESIGN 6.3). Owner strings never enter
  `apiKey`/`headers`, which accept `!command`.
- Redirects: Update Desk makes no provider request; Pi does. Pi's redirect
  and cross-origin `Authorization` behaviour is undocumented, so Task 0b V3
  measures it against loopback origins, with an outcome rule. Until then,
  Settings states that it is unvalidated.
- Tests: PLAN Task 14 (`concurrent_saves_one_409_no_mixed_pair`,
  `origin_change_requires_use_or_detach`, canonicalization cases), Task 18
  (`stale_test_completion_labelled_earlier_configuration`).

**Status.** Addressed (design, plan). Redirect behaviour is **pending
validation** (Task 0b V3).

### I4 — Secret exposure, retired keys, streams, partial failure

**Response.** Agreed; the rev-1 "launch only" rule was wrong.

- Three audited plaintext paths: storage serialization inside `ud-secrets`,
  `ApiKey::redaction_matcher` for the redactor, and `ApiKey::inject_env` for
  the child (DESIGN 6.5). The CI call-site listing is described as a
  tripwire, not proof.
- Retired keys stay in the redactor until every `KeyUse` holder (child,
  readers, SSE and transcript queues) has drained, and for at least 10
  minutes (DESIGN 9.4).
- Stream-safe redaction holds back `max_len − 1` characters; JSON-escaped
  (including `\uXXXX`), percent-encoded and base64 forms are matched; JSON
  error bodies are also unescaped and rechecked (DESIGN 9.4).
- Versioned slots and a `credential_ops` journal give truthful *Replace
  incomplete* / *Delete incomplete* states and startup reconciliation;
  `NotFound`, `Unavailable` and `Denied` are distinct, and there is no silent
  backend switch (DESIGN 6.5).
- Tests: PLAN Task 13 (`redacts_secret_split_across_chunks`,
  `redacts_json_escaped_unicode_form`, `late_old_child_output_redacted`,
  `replace_crash_after_put_reconciles`, `keyring_unavailable_not_notfound`).

**Status.** Addressed (design, plan).

### I5 — What the snapshot freezes; artifact guarantees; verification wording

**Response.** Agreed.

- A RenderedPlan (DESIGN 4.1, PLAN Task 9) produces the destination
  (transport, canonical `user@host:port`, host-key and identity
  fingerprints, observed effective user and UID), executable context
  (absolute `argv[0]`, fixed env), artifact with guarantee, full probe
  specs, and template revisions. The snapshot freezes all of it, and the
  executor never re-reads catalog, host table or resolver for an approved
  batch (DESIGN 4.4).
- Artifact guarantees per template (DESIGN 4.2). `npm_global_install` now
  installs a locally downloaded, integrity-checked tarball
  (`enforced_top_level`, with dependencies disclosed as unfrozen). The `npm
  install pkg@version` form is not used. `pip_install` is `version_only` and
  never approval-ready.
- Verification observes version string and path only; Review and Batches say
  *Health not checked* and *Backup restore not tested* unless a separate
  frozen probe exists (DESIGN 5.4).
- Tests: Task 9 `same_version_changed_bytes_detected`, Task 11
  `catalog_and_host_edit_after_approval_ignored`, `executable_path_drift_needs_decision`.

**Status.** Addressed (design, plan).

### I6 — Executor state machine

**Response.** Agreed.

- CAS claim, sorted resource-key acquisition per host package manager,
  pre-dispatch transaction re-reading clock/hash/expiry/stop/delegation and
  the clock high-water mark **after** blocking work, durable `dispatches`
  row before spawn, and never re-dispatch (DESIGN 5.2).
- Lease expiry and SSH disconnect are `uncertain`, never evidence that the
  process stopped; a read-only verify probe is shown and the owner decides
  (DESIGN 5.2).
- `ud_step_next {batch_id, request_id}` stores the first answer per request,
  binds delegation to one launch, and revokes on Stop/Revoke, session end,
  configuration change or key change (DESIGN 5.3). It exists only if owner
  choice 5 includes supervision (PLAN M5).
- Tests: Task 11 (`concurrent_run_batch_claims_once`,
  `expiry_during_resource_wait_not_dispatched`,
  `expiry_during_slow_preflight_not_dispatched`, `conflicting_batches_serialize_on_resource`,
  `crash_after_dispatch_row_is_uncertain_never_rerun`,
  `ssh_disconnect_is_uncertain_remote_may_complete`), Task 21
  (`lost_reply_retry_returns_same_answer_no_advance`).

**Status.** Addressed (design, plan).

### I7 — Evidence publication ordering

**Response.** Agreed. Each check takes `started_seq` from one SQLite sequence
and records `catalog_rev`, `probe_rev`, `scope_rev`. The published
observation is the finished one with the greatest `started_seq` whose
`probe_rev` is current, so a newer fast failure supersedes an older slow
success and a probe edit makes earlier observations ineligible. Decision time
is read after blocking work; future timestamps and backward clocks give
`clock_suspect` (DESIGN 3.5). Tests: PLAN Task 2
(`newer_fast_failure_supersedes_older_slow_success`,
`reverse_completion_order_keeps_newest_started`,
`probe_change_makes_old_observations_ineligible`), Task 3
(`future_finished_at_is_clock_suspect`), Task 4
(`catalog_edit_during_check_publishes_nothing_stale`).

**Status.** Addressed (design, plan).

### I8 — Command capability and SSH boundary

**Response.** Agreed.

- Two tiers: built-in templates with typed, validated parameters (default),
  and owner-trusted custom argv entered in the GUI with a warning and recent
  authentication, badged everywhere and never run by assistant re-checks
  (DESIGN 3.1). Assistant suggestions may name only built-in templates; raw
  argv is rejected at the tool router, and acceptance re-validates.
- SSH: field validation, `-F none` and a fixed option set (including
  `StrictHostKeyChecking=yes`, the app's own `known_hosts`,
  `IdentitiesOnly`, no agent, proxy or multiplexing), `--` before the host,
  an OpenSSH option compatibility check via `ssh -G`, explicit host-key
  enrollment by fingerprint comparison, effective identity observed and
  frozen, non-interactive privilege only (`sudo -n`), and the statement that
  the remote account is not a sandbox (DESIGN 3.1).
- Tests: Task 1 (`catalog_rejects_sh_c_without_custom_trust`, host
  validation), Task 4 (`ssh_argv_exact`, `ssh_refuses_dash_host_before_spawn`),
  Task 6 (`host_form_rejects_option_injection`,
  `enroll_writes_known_hosts_only_after_confirm`), Task 7
  (`suggestion_with_raw_argv_rejected`).

**Status.** Addressed (design, plan). Hostile same-UID processes remain out of
scope, as Astra notes.

### I9 — Missing tasks, order, slices, real tests

**Response.** Agreed. PLAN revision 2:

- New tasks: RenderedPlan and artifact resolution (Task 9), scheduler with
  DST/missed/backward-clock policy (Task 8), Monitoring editors for hosts,
  host-key enrollment, records, custom-command trust and scope (Task 6),
  discovery suggestions and acceptance (Task 7).
- Order: every task lists what it consumes, all earlier. Tool socket and
  extension (Task 16) now precede launch (Task 17).
- Slices: M1 offline inventory → M2 one enforceable updater with approval and
  verification → M3 GUI keys → M4 assistant proposals → M5 supervision
  (conditional on owner choice 5) → M6 more updaters → M7 release
  preparation.
- Real contract tests: a test-kind table (sqlite, proc, http, pi, web), with
  named contract tests per task.

**Status.** Addressed (plan).

### M10 — Release privacy

**Response.** Agreed. DESIGN 12 and PLAN Task 23 cover full history content,
commit metadata (author/committer emails, tags, notes), project text with
private provenance or account-routing labels, `cargo package --list` and `npm
pack --dry-run` contents, and Node/Pi/extension notices. These block
publication only. History is not rewritten without an owner decision; the
plan proposes a sanitized release history for the owner to decide on.

**Status.** Addressed (design, plan) as a publication blocker; owner decision
needed before publication.

### M11 — Mockup states

**Response.** Agreed. Mockup revision 2: the metadata-only row is disabled
with its reason; the batch with a verification mismatch is `partial`; local
check text is state-specific (*key present* only when configured, *no key
saved* otherwise); a distinct **Save settings** button changes
provider/address/model without touching the key; Pi is shown as 1.4.0
exactly. Beyond the finding, Review now shows the local tarball argv, the
destination and effective user, the artifact guarantee caveat and *Health not
checked*; the key hint is labelled as pending owner choice 3; the
assistant-supervision option is replaced by a note that it depends on owner
choice 5; Monitoring shows hosts with enrolled key fingerprints and a
*Custom* record. Checked in headed Chromium on the VNC display (see the
commit's QA note).

**Status.** Addressed (mockup).

### Owner choices

Unchanged and not applied; DESIGN 13 holds the recommendations: (1)
`MIT OR Apache-2.0`; (2) single-use setup link with 30-minute expiry, atomic
consumption, hashed storage and fragment delivery; (3) fingerprint hint;
(4) owner-installed Pi 1.4.0; (5) read/discover/propose only for v1, with
supervision as a separately accepted phase (PLAN M5).

### Declined to judge (by the reviewer)

Recorded as accepted boundaries or future validation, not as gaps the author
dismissed: hostile same-UID isolation (DESIGN non-goal and 7.3 residual
exposure), enterprise multi-user controls (non-goal), real provider
interoperability (manual, after implementation, not authorized now), and
real updater behaviour (fixtures and contract tests only; no live upgrade).

### Objections

None. No R1 finding was rejected.

---

## Part 3 — Items raised by the author during revision

| # | Item | Resolution |
|---|---|---|
| A1 | Pi's `retry.enabled` defaults to `true` with 3 agent-level retries (Pi `docs/settings.md`). In assistant mode this would re-send provider requests the supervisor did not ask for, contradicting I2's no-blind-replay rule and the one-message-one-request billing model. | `retry.enabled: false` in **both** modes, `retry.provider.maxRetries: 0` (DESIGN 7.3, designer's call). Transient failures surface as an error class. Effect pending Task 0b V6. |
| A2 | Pi accepts an unknown model ID with only a stderr warning (E1 run F), so `get_state` echoing the configured model is not evidence it exists. | DESIGN 6.6 reports *Pi does not list this model* from the local catalog; the connection test's `model_not_found` class covers the provider's answer. |
| A3 | Pi creates `auth.json` and `models-store.json` (`{}`, 0600) in the agent directory even when Update Desk writes neither. | Per-launch directories; startup checks `auth.json` holds no credential (DESIGN 7.3); Task 0b V7 checks again after a prompt. |
| A4 | E1 did not record whether the handshake precedes the first RPC response. | PI-COMPATIBILITY wording narrowed; the startup contract waits for the handshake explicitly. |
| A5 | `pi --version` run with the default environment reads the owner's profile. | Startup step 1 runs it with the cleared environment and a scratch agent directory (DESIGN 7.3); Task 0b V8. |
