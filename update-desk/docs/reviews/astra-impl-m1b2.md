# GPT-6 Astra implementation review M1-B2: findings and responses

- **Review:** GPT-6 Astra, round M1-B2 (2026-10-23), verifying the answers
  to M1-B ([astra-impl-m1b.md](astra-impl-m1b.md)).
- **Reviewed:** `1f1375d..41f126c`. The reviewer reported a clean checkout
  with HEAD unchanged at `41f126c`.
- **Verdict:** changes required. I2, I3, I4, I6, m1, m2 and m3 were
  accepted; I1 and I5 were partially resolved. Three Important findings
  remain (R1–R3) and one Minor (R4), all reproduced.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (M1-B2)

> **Verdict: Changes required. M1-B (Tasks 5–8) is not accepted.** Three Important findings and one Minor finding remain. No Critical findings identified.
>
> Reviewed `1f1375d..41f126c`. Paths below are relative to `update-desk/`.
>
> | Finding | Status | Reason |
> |---|---|---|
> | I1 — admission throttle/setup | Partially resolved | Ordinary concurrency is bounded and setup checks validity before hashing. Request cancellation bypasses capacity and failure accounting: R1 below. |
> | I2 — command relocation | Resolved | Trust binds host ID, transport, account, destination, port and identity path. Changed context prevents execution; renewal requires recent authentication. |
> | I3 — imported trust | Resolved | Original synthetic import is refused before creating state. Built-in imports pass. |
> | I4 — proxy cookies | Resolved | Explicit HTTPS proxy origin produces secure cookies. Separate origin-validation defect: R4. |
> | I5 — host cleanup | Partially resolved | Sequential edits reconcile the correct destination, but in-flight enrollment can undo invalidation: R2. |
> | I6 — concurrent key-file writes | Resolved for file transactions | All 16 concurrent writes succeeded and retained entries. Cleanup shares the lock, but its rollback semantics remain defective: R3. |
> | m1 — aliases | Resolved | Removing one hostname preserves the other alias. |
> | m2 — GUI removals | Resolved | Headed browser verified explicit `null` fields and successful backend acceptance. |
> | m3 — concrete warning | Resolved | Warning identifies the selected account and host and updates with selection. |
>
> **Critical**
>
> None.
>
> **Important**
>
> **R1 — Cancelled requests release admission capacity while Argon2 work continues.**
> `crates/ud-web/src/auth.rs:296`, `:440`
>
> `Attempt` belongs to the request future. Cancellation drops it and clears `in_flight`, but dropping the `spawn_blocking` handle does not stop queued or running verification. Its result never reaches `finish`, so failures are not counted.
>
> **Reproduced over loopback HTTP:** with a deliberately occupied blocking pool, 20 TCP-reset requests were admitted, zero failures were counted, and the abandoned verification queue subsequently consumed about four seconds. A separate handler-cancellation test confirmed the same behavior. This permits resource exhaustion and owner starvation despite the one-job bound.
>
> **Minimal fix:** transfer an owned admission permit and completion accounting to the blocking job or a supervisor that survives request cancellation. Retain capacity until work actually finishes and account its result regardless of client disconnection. Apply the same lifetime rule to setup and reauth.
>
> **R2 — In-flight enrollment restores state invalidated by host edits.**
> `crates/ud-web/src/routes/monitoring.rs:363`, `:466`, `:479`, `:532`, `:565`, `:581`
>
> Two reproduced cases:
>
> - Pause enrollment fetch, change the SSH account, then finish fetching. The fetch recreates a pending token after cleanup. Confirmation accepts it because it compares only the destination pattern.
> - Pause confirmation’s final identity probe, change the destination, then finish the probe. Confirmation returns 200 and restores the old identity and enrolled-key record under the edited host ID.
>
> **Minimal fix:** bind enrollment to a host-configuration generation and coordinate edits/deletion with publication. Validate that generation after asynchronous work, atomically with pending-token insertion and identity/key persistence. Refactor `probe_host` so it cannot persist stale identity before validation; cover the standalone identity action too.
>
> **R3 — Failed enrollment deletes another host’s previously trusted key.**
> `crates/ud-web/src/routes/monitoring.rs:570`, `:575`
>
> **Reproduced:** successfully enroll one host, add another host ID sharing its destination, then fail the second host’s quoting probe. Cleanup removes the destination’s entire `known_hosts` entry while the first host’s recorded enrollment remains.
>
> The file mutex serializes writes but does not make rollback ownership-safe. A late failed confirmation can likewise erase a newer successful enrollment.
>
> **Minimal fix:** probe against a private candidate key file before publication, or implement destination-serialized/versioned rollback that restores only this operation’s changes. Preserve previously trusted/shared and subsequently committed keys, and keep stored enrollment state consistent.
>
> **Minor**
>
> **R4 — Public origins are neither fully validated nor canonicalized.**
> `crates/ud-web/src/lib.rs:223`, `:227`, `:240`
>
> Reproduced acceptance of `https://:`, `https://[]` and `https://desk.example:99999`. Valid spellings such as `https://desk.example:443` and `https://DESK.example` are retained verbatim, although browsers serialize their origin as `https://desk.example`. Exact Origin comparison consequently rejects legitimate setup/login/mutations.
>
> **Minimal fix:** parse and validate the URL authority and port, reject credentials/query/fragment/non-root paths, and store the canonical serialized HTTP(S) origin. Validate scheme consistency with TLS/proxy configuration.
>
> **Checks performed**
>
> - Offline workspace suite: **248 reported passed, 0 failed, 2 ignored**. Two reported passes were browser-gated early returns.
> - Separate headed Chromium run on `DISPLAY=:1`: **2/2 passed**, including extended checks for warning selection and GUI null removals.
> - Independent scratch integration tests: **10/10 passed**, including all five adapted original reproductions, enrollment races, shared-key cleanup and origin edge cases. Defect reproductions assert the defective behavior.
> - Cancellation tests: **2/2 passed**, including actual HTTP TCP resets.
> - Five host-context mutations changed trust context; three invalid context values were rejected. Parent changes do not redirect execution—the runner uses the record’s own host.
> - Original synthetic custom-command import: rejected; no state directory created.
> - Formatting, Clippy with warnings denied, and diff whitespace checks: passed.
>
> The stale-command branch records `unknown/custom_trust_stale` and continues upstream/notes checks. Setup’s pre-check and atomic consumption are sound apart from cancellation lifetime. The existing M4 full-validation condition and documented scheduler crash window remain unchanged.
>
> **Limits and final repository state**
>
> No external network requests, real SSH, inference, registry traffic, live software checks/discovery, deployment, migration or push occurred. Tests used synthetic fixtures and isolated loopback networking.
>
> I read **nothing under `~/.codex`**, `~/.pi`, `~/.ssh` or `~/.dsh`, and no real credential, cookie or key material.
>
> Repository files were unchanged. Scratch sources/logs remain under `$SCRATCH/udpi-astra-m1b2/`; the 2.2 GB build directory was deleted.
>
> - `git status --porcelain=v1`: empty
> - Branch: `main`
> - HEAD: `41f126c157a1d5f7636381c99f3e7cb6202d36ab`

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| R1 | Cancellation releases the slot while Argon2 continues | `Attempt` now owns a clone of the app state and is moved into the `spawn_blocking` job, which calls `finish` itself after the Argon2 work. The slot stays taken until the work really ends, and a failure is counted even if the client has gone. This applies to login, reauth and setup. | `cancelled_login_keeps_the_slot_and_counts`: drives the router with `tower::ServiceExt::oneshot`, drops the handler future after 5 ms, then checks that a correct login is refused while verification runs and that the cancelled failure counts towards the lockout. Mutation-checked: finishing in the request again makes it fail. | Resolved |
| R2 | In-flight enrollment restores invalidated state | A new `host_ops` lock serializes host edits and deletes (`edit_catalog` and `forget_host`) with every publication of enrollment results. A pending enrollment records the full `HostSpec` it was fetched for. `unchanged()` compares the current host configuration with that snapshot, under the lock, at three points:<ul><li>when inserting the pending token after a fetch;</li><li>before probing at confirmation;</li><li>immediately before writing `known_hosts`, the key record and the identity.</li></ul>`probe` no longer stores anything. The standalone identity action publishes only after the same check. A host edit during a fetch, a confirmation or an identity check returns 409 and saves nothing. | `host_edit_during_fetch_discards_the_fetch` and `host_edit_during_confirmation_publishes_nothing` (the fake `ssh` pauses for 1 s during the fetch or the identity probe; no pending token, no key or identity record, empty `known_hosts`). Mutation-checked: removing the publish-time check fails the confirmation test. | Resolved |
| R3 | Failed enrollment deletes a shared trusted key | Confirmation probes through `SshTransport::with_known_hosts(candidate)`, a private 0600 candidate file that trusts only the fetched key. The candidate is deleted afterwards. The app's `known_hosts` is written only after every probe passes, so a failure publishes nothing and there is nothing to roll back. On success, every host whose destination shares the entry has its recorded key updated, so the stored state matches the file. | `failed_enrollment_keeps_a_shared_trusted_key` (shared destination, second host fails quoting: first host's key line and record kept, no candidate files left) | Resolved |
| R4 | Origins not validated or canonical | `public_config` parses the origin with `url`. It requires http(s), a non-empty host, a valid port, no credentials, query or fragment, and only an empty or `/` path. It stores `Url::origin().ascii_serialization()`, which is lower-case and drops the default port, matching what browsers send. An https origin still requires TLS or a proxy. | `public_origin_is_validated_and_canonical` (the reviewer's three bad forms plus five more; `:443`, upper case, trailing `/` and IPv6 canonicalized) | Resolved |

**State after the responses:** 253 workspace tests pass, plus 2 browser
tests when `UD_PLAYWRIGHT_NODE` is set. Clippy and fmt are clean.
