# Pi compatibility record

Status: evidence for the Pi compatibility gate (PLAN Task 0). It records
what was actually run: against Pi 1.7.0 on 2026-12-02 (the supported
version) and, before it, against Pi 1.4.0 on 2026-10-22, whose record below
also describes the method. Each run was E1 (keyless startup) and gate 0b
(provider requests against a loopback fake provider). The record keeps
that separate from what is only documented or still unvalidated. No real
provider, real key or model inference was involved.

## Pinned version

- Supported: `@earendil-works/pi-coding-agent` **1.7.0** exactly, gated on
  2026-12-02 (below). `engines.node` is `>=22.19.0`; the gate ran on
  Node.js v24.22.3 (the system's NodeSource `nodejs` package).
- Support is pinned to `1.7.0`, not `1.7.x`. Any other version, including
  1.4.0 and a later 1.7 patch, shows *Pi version not validated* until the
  gate in PLAN Task 0 is re-run for it and this file records the result.
- Pi 1.4.0 was the supported version until then. Its record follows the
  1.7.0 one.

## Gate for Pi 1.7.0 (2026-12-02)

Owner decision (2026-12-02, REQUIREMENTS *Model for real tests*): use the
latest Pi release, 1.7.0 (npm `latest`), with OpenAI's `gpt-5.4-mini`.

**Install.** `npm install --save-exact --ignore-scripts
@earendil-works/pi-coding-agent@1.7.0` into an empty scratch directory
outside the repository: 123 packages. Pi's own dependencies are exact
versions in its `package.json`, as are the HTTP clients behind V3 (`openai`
7.59.0 and `@anthropic-ai/sdk` 0.129.0 in pi-ai, `undici` 8.12.4). The only install script in the tree,
`protobufjs`'s, did not run. Nothing was installed globally, and the
owner's own Pi and `~/.pi` were not used. `PI_CLI` was the package's
`dist/bundle/cli.js`.

**Method.** The E1 harness (appendix) and gate 0b's `tests/pi-gate/`, with
the isolation of the 1.4.0 record: a user and network namespace per run,
an environment built from nothing, fresh per-run directories, a synthetic
key per run, the loopback provider, and the network logger. Its positive
control again logged `fetch` and `connect` and failed with `ENETUNREACH`.
Changes from the 1.4.0 runs:

- **The launch has no telemetry setting.** Pi 1.7.0 removed install
  telemetry, `enableInstallTelemetry` and `PI_TELEMETRY`; neither appears
  in its `dist`. The gate ran twice. The first pass used the 1.4.0 launch
  (both still set) and the second used the launch Update Desk 1.7.0 ships
  (neither set: `gate.mjs` and DESIGN 7.3). Every run's request counts,
  key findings, settled states, handshakes and exit codes were the same in
  both passes. The tables report the second pass, and E1 was repeated
  without `PI_TELEMETRY`.
- **Ten new specs**, 135 in all:
  - `v6-oc-idle` and its control `v6c-oc-idle`: since 1.5.1, Pi warms
    prompt caches between runs too (`cacheWarming` defaults to `"idle"`).
  - Eight `b*-openai54m*` runs with built-in `openai` and the owner's model
    `gpt-5.4-mini`.
- **Runs in parallel:** ten specs at a time (`xargs -P 10`), each in its
  own namespace with its own loopback. The timing-sensitive runs (slow
  stream, idle, lifecycle) showed the expected timings below.

### E1 (Pi 1.7.0)

Runs A–F as in the 1.4.0 table, with the same results and one difference.
All exited 0, both RPC responses succeeded, `get_commands` was empty, and
no network attempt was logged. The handshakes were A, B and D
`[ud_probe, ud_other]` (active = all), E `[ud_probe]`, and C none. F warned
about the unknown model as before. Pi created `auth.json` and
`models-store.json` as `{}` (2 bytes, 0600), and nothing else.

**Difference:** every run without `--provider` (A–E) now prints on
stderr: `Warning: No models available. Use /login to log into a provider
via OAuth or API key. See:` followed by two documentation paths.
`get_state` then reports the model `unknown`. Update Desk always passes
`--provider` and `--model`, and no gate 0b run printed this warning.

### Gate 0b (Pi 1.7.0)

| Check | Result |
|---|---|
| V1 provider request under `--offline` | **pass, all three API modes** (`v1-*`, `v1a-oc`): the same one request, paths and key headers as with 1.4.0; streamed reply, `agent_settled` (`aborted: false`), exit 0, no stderr; handshake `[ud_probe]` in the assistant profile. |
| V2 no unintended network | **pass**: idle for 120 s with no attempt; with one prompt, one `connect` to `127.0.0.1:18080`. |
| V3 redirects | **pass for `openai-completions` and `openai-responses`; FAIL for `anthropic-messages`**, the same as 1.4.0. Pi follows all four codes. Cross-origin, the OpenAI modes drop `Authorization` and no form of the key appears anywhere. `anthropic-messages` sends `x-api-key` with the raw key to the other port and to `127.0.0.2` for 301, 302, 307 and 308. With `authHeader: true` the key is still forwarded. |
| V4 `get_available_models` | **pass**: no network under `--offline`; lists only `udgate/gate-model`. With `OPENAI_API_KEY` set it lists built-in `openai`'s 41 chat models, `gpt-5.4-mini` among them. |
| V5 prompt lifecycle | **pass**, the same as 1.4.0. `disposition: "started"`. The second `prompt` was refused with the same text. `abort` gave `agent_settled` with `aborted: true`, and its response again arrived **after** `agent_settled` in every mode. The `prompt` response came before `agent_start` in every run. With the 7.3 settings the event names are those of 1.4.0. |
| V6 no automatic extra requests | **pass**. 500/429: 1 request (controls 4). Overflow/length with history: 3 (controls 6). Tool turn: 2. Provider retry: 1 (`maxRetries: 2`: 3). Slow second reply held 70 s: 2 requests; the control sent a third at 20.0 s with `max_completion_tokens: 1`. **Idle** (new): after one settled prompt the assistant session sat idle 70 s. It sent no further request with `cacheWarming: "off"`; the control sent three warm-ups, at 20.0, 40.1 and 60.1 s. |
| V7 credential files | **pass**: `auth.json` and `models-store.json` `{}` (0600); no form of the key in any launch file. |
| V8 isolated `--version` | **pass**: prints `1.7.0`, exits 0, creates no file and makes no network attempt. |
| V9 startup failures | recorded; the same shapes as 1.4.0. A syntax error or a missing extension exits 1 with empty stdout, the same `Error: Failed to load extension "<path>": …` line and `Hint: Start without extensions using "pi -ne".` An unknown flag exits 1 with `Error: Unknown option: --no-such-flag`. Each exits within about 0.2 s of spawn. With an extension that has no `ud_*` tool, Pi starts and the handshake reports `[]`. |

Built-in providers, base URL overridden to loopback (DESIGN 6.3): `openai`
(`gpt-4.1-mini`, key with or without `sk-`) passes V1, V2, V3 (all 12
redirect runs), V5, V6 (500/429 1 vs control 4; overflow/length 3 vs 6;
tool 2) and V7. `anthropic` passes V1 and fails V3 as before.

**The owner's model.** `openai` with `gpt-5.4-mini` (`b*-openai54m*`)
behaves like `gpt-4.1-mini`:

- V1: one `POST /v1/responses` with `Authorization: Bearer <key>`, in both
  profiles.
- V3: 307 to another port and 302 to `127.0.0.2`; the key is dropped.
- V5: the same lifecycle.
- V6: 500 gives 1 request (control 4); the tool turn gives 2.

Pi's built-in metadata for it is `openai-responses` at
`https://api.openai.com/v1`, reasoning, with a 400,000-token context.

Event names seen with Pi's defaults (controls) add `entry_appended` to the
1.4.0 list: a `context_edit` session entry after an error or retry. No run
with the 7.3 settings emitted it. The RPC client passes unknown event
types to the session as events.

**Source reading** (the 1.7.0 `dist`, not run):

- `isChatGPTSignIn` is unchanged: it applies to provider `openai` at
  exactly `https://api.openai.com/v1` with a key not starting `sk-`.
- `_checkCompaction` still returns first when compaction is disabled.
- `PI_SKIP_VERSION_CHECK` is still read.

**Built-in catalog differences** from 1.4.0 that affect
`providers/providers.toml`:

- Qwen Token Plan's two providers moved to new base URLs
  (`token-plan.maas.qwencloudapi.com` and
  `token-plan.maas.qianwenaiapi.com`).
- Their key variables are now per plan, `QWEN_TOKEN_PLAN_TEAM_API_KEY` and
  `QWEN_TOKEN_PLAN_TEAM_CN_API_KEY` (Pi still falls back to the old shared
  ones).
- The Individual plans have their own rows in the key table
  (`qwen-token-plan-individual`, `qwen-token-plan-individual-cn`).

Every other listed provider's API mode, default base URL and key variable
is unchanged.

**Other 1.5–1.7 changes checked against the design:**

- **Connection failures name their cause.** Pi now appends the deepest
  cause to the SDK's message (`withCauseDetail` in pi-ai). A refused
  connection is therefore `Connection error.: connect ECONNREFUSED
  127.0.0.1:<port>`, not `Connection error.` alone. The product's
  real-Pi test `real_pi_conntest_unreachable_and_timeout` found this (the
  gate has no closed-port run). The connection test classified the new
  form as `provider_error`; it now classifies both forms as
  `network_unreachable` (DESIGN 6.7), with regression cases.
- Tool arguments are validated with `@earendil-works/pi-schema`, which
  coerces loosely typed values (numeric strings, a single value into an
  array) and ignores TypeBox-only features. The extension uses only plain
  JSON Schema builders. `T.Record` still validates its values (checked
  directly against pi-schema), and the desk validates every call again.
- RPC shutdown: after stdin EOF or SIGTERM, Pi waits for pending work
  before it exits, and a second signal exits at once (`docs/rpc.md`).

**The product's real-Pi tests** (the ignored tests in `tests/real_pi.rs`
and `tests/pi_update.rs`, 12 in all) passed against 1.7.0. They ran in a
`bwrap` sandbox with only the loopback (the header of `tests/real_pi.rs`).
The run used the binaries built on the build host from this change, the
loopback provider and synthetic keys. Two fixes came out of the run:

- the classification above;
- a stale ledger count in the update test's assertion, which now lists
  the ledger as its fake-Pi twin does.

### Exit criterion and consequences (Pi 1.7.0)

Met, as for 1.4.0. V1, V2, V5, V6 and V7 pass, and V3 passes for
`openai-completions` and `openai-responses`. Enabled for 1.7.0: the two
OpenAI-compatible endpoint entries and built-in `openai`.
`anthropic-messages` stays **disabled** (built-in `anthropic`, MiniMax and
the Anthropic-compatible endpoint): Pi 1.7.0 still sends the key to a
redirect target. The 1.4.0 design consequences (the abort response after
`agent_settled`, the V9 startup classes, and redirected content in the
OpenAI modes) hold unchanged. In addition:

- The launch no longer sets `PI_TELEMETRY` or `enableInstallTelemetry`.
- The catalog's Qwen entries follow 1.7.0's metadata; the two Individual
  entries are added, disabled like every ungated built-in.
- The connection test reads `Connection error.: <cause>` as
  `network_unreachable`.

### What the 1.7.0 gate does not establish

The 1.4.0 list below still applies, for 1.7.0, with these changes:

- Idle cache warming is now validated at runtime: one custom
  `openai-completions` model, assistant profile, 70 s idle.
- Still not established: built-in providers other than `openai` and
  `anthropic`, and any real provider or proxy.
- `gpt-5.4-mini` was run only against the loopback provider, which
  accepts any request body. Whether a real endpoint accepts the reasoning
  fields Pi sends for it is outside this record.
- Error bodies over 4,000 characters: Pi cuts them
  (`MAX_PROVIDER_ERROR_BODY_CHARS`). The connection test then cannot read
  their `code` or `message` and reports `provider_error` (or the status's
  class) with the text as given. No run used such a body.

## Pi 1.4.0 record (2026-10-22)

The method below is the one both gates used. Its results are for Pi 1.4.0,
which Update Desk no longer supports.

### Experiment E1: keyless, inference-free startup in isolation

Purpose: check that the launch flags, the explicit extension, the `ud_*` tool
wildcard, the `session_start` handshake and the conn-test profile behave as
DESIGN 7 assumes, without a key, a model request or external network.

Isolation:

- `unshare -rn` (new user and network namespace: no external network; only a
  down loopback).
- `env -i` with only `PATH=/usr/bin:/bin`, `LANG=C.UTF-8`, a fresh empty
  `HOME`, a fresh empty `PI_CODING_AGENT_DIR`, `PI_TELEMETRY=0`,
  `PI_SKIP_VERSION_CHECK=1`. No provider key variable was set. The owner's
  Pi profile was not used.
- Working directory: a fresh empty folder.
- A Node preload (`--import`) logged every `fetch`, `dns.lookup` and
  `net.Socket.connect` call to a file. Positive control: the same preload in the
  same namespace logged a deliberate `fetch("http://192.0.2.1/")` (fetch and
  connect entries; the request failed with `ENETUNREACH`). The logger
  therefore sees Node-level network attempts; it would not see native code
  that bypasses Node's `net` module.
- Input: `get_state`, `get_commands`, then stdin closed after 6 s.
- Synthetic extension: registers `ud_probe` and `ud_other` (TypeBox
  `Type.Object({})`) and writes `pi.getActiveTools()` and `pi.getAllTools()`
  to a file on `session_start`.

Common flags: `--mode rpc --no-session --no-approve --no-mcp --no-skills
--no-prompt-templates --no-context-files --no-themes --append-system-prompt
<file>`.

| Run | Extra flags | Exit | Result |
|---|---|---|---|
| A | `--no-extensions -e ext.ts` (imports `Type` from `@earendil-works/pi-ai`) `--tools 'ud_*' --offline` | 0 | Both RPC responses `success:true`; `get_commands` empty; handshake active = all = `[ud_probe, ud_other]`; no stderr; no network attempt logged |
| B | same, extension imports `Type` from `typebox` (as Pi's own examples do) | 0 | Same as A |
| C | `--no-extensions --no-tools --offline` (conn-test profile, no extension) | 0 | Both responses succeed; no handshake (no extension); no network attempt |
| D | as A without `--offline` | 0 | Same as A; no network attempt within the 6 s window (inconclusive; see below) |
| E | as A, but the extension's second tool is named `zz_extra` | 0 | Handshake active = all = `[ud_probe]`: the plain `ud_*` pattern excluded a non-matching extension tool |
| F | as A plus `--provider anthropic --model example-model-medium` (no key) | 0 | Startup succeeds without a key; stderr: `Model "example-model-medium" not found for provider "anthropic". Using custom model id.`; `get_state` reports that model id with the provider's built-in base URL |

Files Pi created in the empty agent directory in every run: `auth.json` and
`models-store.json`, each exactly `{}` (2 bytes, mode 0600). Nothing in
`HOME` or the working directory.

#### What E1 establishes

- Pi 1.4.0 accepts every lockdown flag above in RPC mode.
- An extension loaded with `-e` from outside Pi's install tree resolves both
  `@earendil-works/pi-ai` and `typebox`; type-only imports of
  `@earendil-works/pi-coding-agent` are erased.
- `--tools 'ud_*'` is a plain allowlist pattern: matching extension tools are
  active, non-matching extension tools are absent from `getAllTools()` too.
- `session_start` fires in RPC mode during startup without any prompt, and
  `getActiveTools()` is available there. E1 did not record the order of the
  handshake file relative to the first RPC response, so the startup contract
  (DESIGN 7.3) waits for the handshake explicitly rather than assuming it
  precedes any response.
- The conn-test profile (`--no-tools`, no `-e`) starts and answers RPC with no
  extension. It must therefore not wait for a handshake (DESIGN 7.3).
- Pi writes `auth.json` and `models-store.json` itself even when Update Desk
  writes neither. DESIGN 7.3 now requires a fresh per-launch agent directory
  and a post-start check that `auth.json` holds no credential.
- An unknown model ID is accepted with only a stderr warning, so `get_state`
  echoing the configured model is not evidence that the model exists.

#### What E1 does not establish

(Gate 0b below has since covered the provider-request, offline, redirect
and prompt-lifecycle items in this list, for Pi 1.4.0.)

- Whether `--offline` / `PI_OFFLINE=1` affects an explicit provider request.
  The documentation says it "disables automatic network activity, including
  model catalog refreshes" (`docs/cli.md`, `docs/environment-variables.md`).
  No provider request was made. Policy in DESIGN 7.3 is to pass `--offline`
  in both modes; the gate must confirm a provider request still works with it
  (future validation, with a synthetic loopback endpoint, not a real provider).
- Whether Pi ever refreshes its catalog in the background without `--offline`.
  Run D saw no attempt in 6 s, which proves nothing about later timers.
- Redirect handling, `Authorization` forwarding across origins, or any
  behaviour of a real provider.
- Behaviour when a prompt is sent, queued, aborted or interrupted.
- Any version other than 1.4.0.

Disclosure: before E1, the author ran `pi --version` once with the default
environment to identify the installed version. It printed `1.4.0` and exited;
it was not isolated from the owner's profile, and no other command used that
profile.

### Gate 0b: provider requests against a loopback provider (2026-10-22)

Purpose: PLAN Task 0b, validations V1–V9. Every run used a **synthetic key**
(`ud-test-` plus 32 random hex characters, new per run) and a fake provider
on loopback. No real provider, no real key, no inference and no external
network were involved.

Harness: `tests/pi-gate/` (`run_gate.sh`, `gate.mjs`, `loopback_provider.mjs`,
`netlog.mjs`, `analyze.mjs`, synthetic extensions, one JSON spec per run
under `specs/`). Run it as `PI_CLI=<pi dist/bundle/cli.js>
OUT=<scratch dir outside the repository> tests/pi-gate/run_gate.sh
tests/pi-gate/specs/*.json`, then `node tests/pi-gate/analyze.mjs
<OUT>/<run>...`. `analyze.mjs` reports where the key was found but never
prints it.

Isolation and launch:

- Each run gets its own `unshare -rn` (new user and network namespace) with
  `lo` brought up. The fake provider listens on `127.0.0.1:18080`, and for
  V3 also on `127.0.0.1:18081` and `127.0.0.2:18080`.
- Pi gets the DESIGN 7.3 launch: the full flag set including `--offline`,
  `--provider udgate --model gate-model`, and either the connection-test
  profile (`--no-tools`) or the assistant profile (`-e <synthetic
  extension> --tools ud_*`). It also gets a fresh per-run launch directory
  (`agent/`, `home/`, `cwd/`, `append.md`), the 7.3 `settings.json`, and a
  `models.json` with one compatible provider whose `apiKey` is
  `"$UD_API_KEY"`.
- The environment is built from nothing. It holds the 7.3 variables (`PATH`,
  `HOME`, `LANG`, `PI_CODING_AGENT_DIR`, `PI_OFFLINE=1`,
  `PI_SKIP_VERSION_CHECK=1`, `PI_TELEMETRY=0`, `UD_API_KEY`) plus the
  harness-only additions `NODE_OPTIONS` (the network-logger preload) and
  `UDX_NETLOG`/`UDX_HANDSHAKE`. The product's `UD_TOOL_SOCKET`/
  `UD_TOOL_TOKEN` are absent: the synthetic extension writes its handshake
  to a file instead of a socket.
- Control runs (`v6c-*`) are identical except that they have no
  `settings.json`, so Pi's defaults apply. They show that each Pi mechanism
  would have fired, so that "one request" with the 7.3 settings means the
  setting worked.
- Network logger positive control, repeated with this logger version in the
  same kind of namespace: a deliberate `fetch("http://192.0.2.1/")` logged
  `fetch` and `connect {host: 192.0.2.1, port: 80}`, and failed with
  `ENETUNREACH`.

Results: 125 run specifications, all against Pi 1.4.0 (`v*` for the custom
compatible provider, `b*` for built-in providers, below). The table reports
the last run of each. Reruns: `v9-noud` after its extension gained a
handshake, and the two slow runs (see the cache-warming note). Earlier
harness-debugging attempts of `v1-oc` failed before Pi started (a
preload-path quoting bug) and are not counted.

| Check | Runs | Result | Observations |
|---|---|---|---|
| V1 provider request under `--offline` | `v1-{oc,or,am}`, `v1a-oc` | **pass, all three API modes** | One request each, a streamed reply, `agent_settled` (`aborted: false`), exit 0, no stderr. Key header: `Authorization: Bearer <key>` for `openai-completions` and `openai-responses`; `x-api-key: <key>` for `anthropic-messages`. Paths: `/v1/chat/completions`, `/v1/responses`, `/v1/messages?beta=true`. In the assistant profile the handshake reported active tools `[ud_probe]`. |
| V2 no unintended network | `v2-idle`, `v2-prompt` | **pass** | Assistant profile held open 120 s. Idle (`get_state`, `get_available_models`, no prompt): no network attempt logged. With one prompt: one `connect` to `127.0.0.1:18080` and nothing else. |
| V3 redirects | `v3-{oc,or,am}-{301,302,307,308}-{same,port,ip}` (36) | **pass for `openai-completions` and `openai-responses`; FAIL for `anthropic-messages`** | Pi follows every redirect in every mode, and each turn still settles normally. 301/302 become a body-less `GET`; 307/308 repeat the `POST` with the full request body. Same origin (another path): the key is sent again, as expected. Another port or `127.0.0.2`: the OpenAI modes drop `Authorization` and no form of the key appears in any header, the URL or the body. `anthropic-messages` **sends `x-api-key` with the raw key to the other origin** for all four status codes and both cross-origin targets. |
| V4 `get_available_models` | all prompt runs | **pass** | Answers under `--offline` with no network attempt. Lists only `udgate/gate-model`; no built-in provider's models appear without their keys. |
| V5 prompt lifecycle | `v5-{oc,or,am}` | **pass** | `prompt` → `disposition: "started"`. A second plain `prompt` while streaming → `success: false`, error *Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message.* `abort` → `agent_settled` with `aborted: true`, last assistant `stopReason: "aborted"`. **The `abort` response arrived after `agent_settled`** in all three modes. In every run of the gate, the `prompt` response arrived before `agent_start`; no event preceded it. Event names seen: `agent_start`, `turn_start`, `message_start`, `message_update`, `message_end`, `turn_end`, `agent_end`, `agent_settled`, `response`, and with defaults also `auto_retry_start`, `auto_retry_end`, `compaction_start`, `compaction_end`. |
| V6 no automatic extra requests | `v6-*` and controls `v6c-*` | **pass** | 500 and 429 in all three modes: 1 request each with 7.3 settings; **4** each in the controls (agent-level retry, with `auto_retry_*` events). Overflow error body and early `length` stop, after two large replies so there is history to compact (`v6*-{oc,am}-compact-*`): 3 requests (the three prompts) with 7.3 settings; **6** in the controls (`compaction_*` events; a summary pass and a retry). Without such history the controls also sent only 1 request, so those single-prompt runs prove nothing about the setting. Slow second reply held 70 s, with a model given `promptCache.short: 30` and costs so that warming qualifies (`v6*-oc-slow`): see the cache-warming note below. Tool-using turn, all three modes: 2 requests for 2 model turns (`toolUse`, then `stop`). Provider-level retry (`v6p-*`, added after review G1): Pi's default for `retry.provider.maxRetries` is already 0, so the `v6c-*` controls cannot show that setting doing anything. With agent retry off and `retry.provider.maxRetries: 2`, a 500 produced **3** requests in each mode, against 1 with the 7.3 value 0. So Pi honours the setting, and 0 gives one request. |
| V7 credential files | V1, V6 tool and slow runs | **pass** | After a completed prompt, `auth.json` and `models-store.json` are `{}` (2 bytes, mode 0600), and no file under the launch directory contains any searched form of the key. |
| V8 isolated `--version` | `v8-version` | **pass** | Prints `1.4.0`, exits 0, creates no file in `HOME` or the agent directory, and makes no network attempt. |
| V9 startup failures | `v9-*` | recorded | Extension syntax error: exit 1, no stdout, stderr `Error: Failed to load extension "<path>": Failed to load extension: ParseError: …` plus a `Hint:` line. Missing extension path: exit 1, no stdout, `Error: Failed to load extension "<path>": Extension path does not exist: <path>` plus the hint. Unknown flag: exit 1, no stdout, `Error: Unknown option: --no-such-flag`. Extension with no `ud_*` tool under `--tools ud_*`: **Pi starts normally** (exit 0, `get_state` succeeds) and the handshake reports active tools `[]`. All failures came within about 2 s of spawn. |

Built-in providers (`b*` runs, plus `v6*-or-compact-*` and
`v3-am-authheader-307-port`). DESIGN 6.3 configures a built-in provider by
overriding its `baseUrl` in `models.json`, with the key in the provider's own
environment variable. These runs do exactly that, with the base URL pointing
at the loopback provider:

| Check | Runs | Result |
|---|---|---|
| V1 | `b1-openai` (key `sk-…`), `b1-openai-nosk` (key without `sk-`), `b1a-openai`, `b1-anthropic` | **pass**. Built-in `openai` (model `gpt-4.1-mini`, API `openai-responses`, `OPENAI_API_KEY`) sent one `POST /v1/responses` with `Authorization: Bearer <key>`, with either key shape. Built-in `anthropic` (model `claude-haiku-4-5`, `ANTHROPIC_API_KEY`) sent `x-api-key`. With its key present, `get_available_models` lists that provider's built-in models (offline). |
| V2 | `b2-openai-idle`, `b2-openai-prompt` | **pass**. 120 s idle: no network attempt; with a prompt: only the loopback provider. |
| V3 | `b3-openai-*` (12), `b3-anthropic-{307-port,302-ip}` | **openai passes** (same as the custom runs). **anthropic fails**: `x-api-key` is sent to the other origin. |
| V3 with `authHeader: true` | `v3-am-authheader-307-port` (custom `anthropic-messages`) | **still fails**. Pi then sends both `Authorization: Bearer <key>` and `x-api-key: <key>`; the redirect drops the first and forwards the second. `authHeader` is therefore no remedy. |
| V5 | `b5-openai` | **pass**, same lifecycle as the custom runs. |
| V6 | `b6-openai-*`, `b6c-openai-*` | **pass**. 500/429: 1 request (controls 4). Overflow/length with history: 3 (controls 6). Tool turn: 2. |
| V6 overflow/length for custom `openai-responses` | `v6-or-compact-*`, `v6c-or-compact-*` | **pass**: 3 requests (controls 6). |
| V7 | all of the above | **pass**: `auth.json` `{}`; no key in launch files. |

Source reading, not run: for built-in `openai` with its real base URL
`https://api.openai.com/v1`, Pi 1.4.0 treats a key that does not start
with `sk-` as a *Sign in with ChatGPT* token (`isChatGPTSignIn` in
`openai-responses.js`). The overridden-base-URL runs above cannot show
that branch.

Cache-warming note (V6): the fake provider reports 1,000,000 prompt tokens
so that warming would pay off. The model has `contextWindow: 2000000`, so
Pi does not clamp its output limit. In the control, Pi sent a third request
20.0 s into the slow second reply: the same 4 messages with
`max_completion_tokens: 1`, at 90% of the 30 s cache lifetime, as
`cache-warmer.js` schedules it. With `cacheWarming: "off"`, no request
followed in 70 s. (A first attempt with the default context window made Pi
clamp the second real request to `max_completion_tokens: 1`, an artifact of
the inflated usage. Both slow runs were repeated with the larger window, and
these are the repeated results.)

Searched key forms (V3, V7): raw, `Bearer <key>`, base64 of each, and
percent-encoded. The synthetic key is lowercase hex, so its percent-encoded
form equals the raw form.

#### Exit criterion and design consequences

Task 0b's exit criterion is met for **`openai-completions` and
`openai-responses`**: V1, V2, V5, V6 and V7 pass, and V3 passes for both
modes. `anthropic-messages` fails V3. Under DESIGN 6.3, that mode is
**disabled for Pi 1.4.0**. This covers every catalog entry that uses it: the
Anthropic-compatible endpoint and any built-in provider whose Pi `api` is
`anthropic-messages`. The UI says *Not supported with this Pi version: it may
send your key to another address*. Built-in `anthropic` was run and fails
the same way. Setting `authHeader: true` does not help.

Enabled for Pi 1.4.0: OpenAI-compatible endpoints in both OpenAI modes, and
built-in `openai`. A built-in provider has its own code branches (for
example `isChatGPTSignIn`), so the gate covers only the provider IDs that
were run (DESIGN 6.2).

Other consequences, applied in DESIGN and PLAN:

- RPC client (DESIGN 7.6): Stop must not wait for the `abort` response
  before treating `agent_settled` as the end of the run. The response can
  arrive after it.
- Startup classification (Task 17): the three load failures exit 1 with
  stdout empty and one recognizable `Error:` line on stderr. An extension
  with no matching tool does not fail startup, so step 4 (exact active-tool
  set) is the check that catches it.
- Redirects in the OpenAI modes send the conversation body (307/308)
  directly to the other origin, without the key. That origin therefore
  receives the conversation content. The gate is about credentials, so this
  is an **accepted, disclosed limitation**, not a gate failure: the owner
  chooses the endpoint, and a redirecting endpoint can pass content
  onwards. (Wording corrected after review G1, which pointed out that the
  earlier text understated this.)

#### What gate 0b does not establish

- The behaviour of any real provider, real key or real model, including
  whether a real provider ever redirects.
- That the network logger sees everything: it observes Node's `fetch`,
  `dns.lookup` and `net.Socket.connect`, not native code that bypasses
  them. Pi's SDK requests were logged as `connect` entries, not `fetch`.
- That events can never precede the `prompt` response. None did here, but
  DESIGN 7.6 keeps the buffering rule.
- Threshold compaction (the context-size trigger, as opposed to the overflow
  and length recovery tested here). That `compaction.enabled: false` stops it
  rests on source reading (`_checkCompaction` returns first when disabled),
  not on a run. Also untested: idle cache warming
  (`cacheWarming: "idle"`), and the agent-level retry with `Retry-After`
  headers.
- Redirects that change scheme (to `https://`, or from HTTPS to HTTP); all
  runs used plain HTTP on loopback.
- Requests that do not complete: the fake provider records a request only
  after its body has been received, so an aborted or incomplete request
  would not be captured. All the redirect requests recorded here completed
  and reached their expected sink.
- Built-in providers other than `openai` and `anthropic`; built-in
  providers at their real base URL; OAuth logins, image inputs, thinking
  levels, or any Pi version other than 1.4.0.
- Whether the harness-only environment additions (`NODE_OPTIONS` preload,
  `UDX_*`) change Pi's behaviour. Nothing suggests they do.

## Documented behaviour relied on (not tested by E1)

From the installed 1.7.0 documentation (`docs/` in the package), re-read on
2026-12-02 against 1.4.0's; the points below hold for both unless noted:

- `rpc-commands.md`: a `prompt` during streaming is rejected unless
  `streamingBehavior` is set; a successful `prompt` response has
  `disposition` `started`, `queued` or `handled`; `abort` "continues queued
  messages when they remain in the session"; `clear_queue` removes and returns
  them.
- `rpc.md`: subscribe to events before sending a prompt; wait for
  `agent_settled`, not `agent_end`; stdout must be read continuously; split
  only on LF. New in 1.7.0: closing stdin or SIGTERM starts an orderly
  shutdown that waits for pending work, and a second signal exits at once.
- `json.md`: `queue_update` carries the complete queue; `agent_settled` has
  `aborted`.
- `models-configuration.md`: a built-in provider ID under `providers` changes
  that provider, and its `baseUrl` also applies to the provider's built-in
  models; `apiKey` and `headers` values accept a literal, `$NAME` or
  `!command`.
- `settings.md`: `httpProxy` is only read from agent-directory settings;
  `retry.enabled` defaults to `true` with `retry.maxRetries` 3 (agent-level
  retry), while `retry.provider.maxRetries` defaults to 0;
  `compaction.enabled` defaults to `true`; `cacheWarming` defaults to
  `"idle"` in 1.7.0 (`"streaming"` in 1.4.0) and can send cache refresh
  requests during runs and, with `"idle"`, for up to 30 minutes between
  them ("Global setting only", which the per-launch agent-directory
  `settings.json` is). 1.7.0 has no `enableInstallTelemetry`. DESIGN 7.3
  sets `retry.enabled: false`, `compaction.enabled: false` and
  `cacheWarming: "off"` in both launch modes so Pi sends no provider
  request on its own. Gate 0b V6 validated agent retry, provider retry,
  overflow/length recovery and cache warming at runtime (idle warming for
  1.7.0 only). Threshold compaction remains source reading only.
- `compaction.md` and `dist/core/agent-session.js` (`_checkCompaction`):
  besides threshold compaction, a provider context-overflow error or an early
  `length` stop can trigger one compact-and-retry recovery. In 1.4.0 and
  1.7.0 `_checkCompaction` returns immediately when compaction is disabled, so
  `compaction.enabled: false` disables both (source reading, not a run).
- `rpc.md`, `rpc-extension-ui.md`: `extension_ui_response` is a separate
  record type answering an `extension_ui_request` by `id`; a cancellation is
  `{"type":"extension_ui_response","id":…,"cancelled":true}`.
- `settings.md`: `defaultProjectTrust` accepts `"ask" | "always" | "never"`
  and can only be set in agent-directory settings; `defaultTools: []`
  disables built-in tools but not extension tools.

## Gate procedure for a new Pi version

Repeat E1 (all six runs) with the new version using the harness in the
appendix, then gate 0b with `tests/pi-gate/run_gate.sh` and every spec in
`tests/pi-gate/specs/`, including the `v6c-*` controls. Record the version, command lines,
exit codes and observations here. Do not change `SUPPORTED_PI_VERSIONS`
without that record.

Release policy (owner decision, DESIGN 7.1 and 13): each Update Desk release
supports exactly one Pi version. When Pi publishes a new release, run this
gate against it. A pass produces a new Update Desk version whose single
supported Pi version is the new one, with this record and the release notes
naming it. A failure is recorded here and the supported version is
unchanged.

## Appendix: E1 harness

As run on 2026-12-02 for Pi 1.7.0, with machine-specific paths replaced by
variables (the 2026-10-22 run for 1.4.0 also set `PI_TELEMETRY=0`). It is gate tooling for maintainers, not product code. Run it
from a scratch directory outside the repository. `PI_CLI` is the path to the
installed package's `dist/bundle/cli.js`; `X` is the scratch directory that
holds these files. It needs `unshare` with unprivileged user namespaces.

`netlog.mjs` (Node preload that logs network attempts):

```js
import net from 'node:net'; import dns from 'node:dns'; import fs from 'node:fs';
const out = process.env.UDX_NETLOG;
const log = (k, a) => { try { fs.appendFileSync(out, JSON.stringify({k, a: String(a).slice(0,200)}) + '\n'); } catch {} };
const oc = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...args) { const o = args[0]; log('connect', typeof o === 'object' ? JSON.stringify({host:o.host,port:o.port,path:o.path}) : JSON.stringify(args.slice(0,2))); return oc.apply(this, args); };
const ol = dns.lookup; dns.lookup = function (h, ...r) { log('dns', h); return ol.call(this, h, ...r); };
if (globalThis.fetch) { const of = globalThis.fetch; globalThis.fetch = (u, ...r) => { log('fetch', u && u.url ? u.url : u); return of(u, ...r); }; }
```

`ext-piai.ts` (synthetic extension; run B imports `Type` from `typebox`
instead; run E renames `ud_other` to `zz_extra`):

```ts
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { Type } from "@earendil-works/pi-ai";
import fs from "node:fs";
export default function (pi: ExtensionAPI) {
  pi.registerTool({ name: "ud_probe", label: "UD probe", description: "synthetic probe tool",
    parameters: Type.Object({}), async execute() { return { content: [{ type: "text", text: "ok" }], details: {} }; } });
  pi.registerTool({ name: "ud_other", label: "UD other", description: "second synthetic tool",
    parameters: Type.Object({}), async execute() { return { content: [{ type: "text", text: "ok" }], details: {} }; } });
  pi.on("session_start", () => { fs.writeFileSync(process.env.UDX_HANDSHAKE!, JSON.stringify({ active: pi.getActiveTools(), all: pi.getAllTools().map((t: any) => t.name ?? t) })); });
}
```

`append.md` contains one synthetic line. `run.sh <label> <extra pi args…>`:

```bash
#!/bin/bash
L=$1; shift; R=$X/run-$L; rm -rf "$R"; mkdir -p "$R"/home "$R"/agent "$R"/cwd
cd "$R"/cwd
{ printf '%s\n' '{"id":"s1","type":"get_state"}' '{"id":"c1","type":"get_commands"}'; sleep 6; } | \
env -i PATH=/usr/bin:/bin HOME="$R"/home LANG=C.UTF-8 PI_CODING_AGENT_DIR="$R"/agent \
  PI_SKIP_VERSION_CHECK=1 \
  UDX_NETLOG="$R"/net.log UDX_HANDSHAKE="$R"/handshake.json NODE_OPTIONS="--import=file://$X/netlog.mjs" \
  timeout 40 unshare -rn /usr/bin/node "$PI_CLI" --mode rpc --no-session --no-approve --no-mcp --no-skills \
  --no-prompt-templates --no-context-files --no-themes \
  --append-system-prompt "$X"/append.md "$@" >"$R"/stdout.jsonl 2>"$R"/stderr.txt
echo "exit=$?" > "$R"/exit.txt
```

Runs: `A --no-extensions -e $X/ext-piai.ts --tools 'ud_*' --offline`;
`B` same with the `typebox` variant; `C --no-extensions --no-tools --offline`;
`D` as A without `--offline`; `E` as A with the `zz_extra` variant;
`F` as A plus `--provider anthropic --model example-model-medium`. Positive
control for the logger: `env -i PATH=/usr/bin:/bin UDX_NETLOG=$X/control.log
unshare -rn /usr/bin/node --import=file://$X/netlog.mjs -e
'fetch("http://192.0.2.1/").catch(()=>{})'` must log a `fetch` entry.
