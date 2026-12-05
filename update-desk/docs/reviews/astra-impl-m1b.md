# GPT-6 Astra implementation review M1-B: findings and responses

- **Review:** GPT-6 Astra, round M1-B (2026-10-23): the first review of PLAN
  Tasks 5–8. The first attempt failed before it started because the model
  was at capacity; this record is the retry, which used the same brief.
- **Reviewed:** `a965212..1f1375d` (`ff006fb`, `9c53c9e`, `bbcf212`,
  `1f1375d`). The reviewer reported a clean checkout with HEAD unchanged.
- **Verdict:** changes required: 0 Critical, 6 Important and 3 Minor
  findings. All Important findings were reproduced except finding 4 (proxy
  cookies), which was identified from the code.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged.

---

## Part 1 — Review text (M1-B)

> **Verdict: Changes required. M1-B is not accepted.**
>
> Reviewed `a965212..1f1375d`. No Critical findings; six Important findings block acceptance. Paths below are relative to `update-desk/`.
>
> **Critical**
>
> None identified.
>
> **Important**
>
> 1. **Concurrent requests bypass login throttling.**
>    `crates/ud-web/src/auth.rs:340`, `:407`
>    Login and reauth release the throttle lock before password verification, registering failures only afterward. **Reproduced: all 20 simultaneous wrong-password requests were verified**, despite the five-attempt threshold. This also permits concurrent expensive Argon2 work. `/setup` likewise hashes before checking whether its code is valid or already consumed.
>    **Minimal fix:** atomically reserve bounded verification capacity shared by login and reauth; calculate backoff from completion time. Bound setup hashing and reject unavailable/invalid setup state before expensive work, retaining atomic consumption afterward.
>
> 2. **An ordinary record edit can relocate a trusted custom command without recent authentication.**
>    `crates/ud-web/src/routes/monitoring.rs:619`
>    The guard examines only the submitted `installed` object. Omitting it preserves an existing custom command while allowing `host` to change. **Reproduced:** after advancing authentication age to 11 minutes, changing `demo-node` to `demo-remote` returned 200 and retained the trusted command. Editing the destination/account behind a host ID presents the same trust-context concern.
>    **Minimal fix:** bind command trust to its execution context; require renewed warning acknowledgement and recent authentication when that context changes.
>
> 3. **Terminal import accepts self-declared custom-command trust.**
>    `crates/update-desk/src/main.rs:106`
>    Import loads trust fields from TOML and saves them as an owner revision without authentication or the command warning. **Reproduced:** a synthetic command bearing a `2000-01-01` trust timestamp imported successfully into a fresh installation without an owner password.
>    Terminal-only import establishes owner initiation for channel selection, but does not satisfy the explicit recent-authentication requirement for trusting commands.
>    **Minimal fix:** reject imported custom commands pending the GUI trust flow, or implement an explicitly approved authenticated terminal trust flow that generates fresh provenance.
>
> 4. **HTTPS through a trusted proxy receives insecure cookies.**
>    `crates/update-desk/src/main.rs:134`
>    `secure_cookies` depends exclusively on built-in TLS. With TLS terminated at the proxy and `--origin https://…`, the browser receives `ud_session` without `Secure` or the `__Host-` prefix.
>    **Minimal fix:** validate the public origin and derive cookie security from the browser-facing HTTPS configuration. Require an explicit secure public-origin configuration for non-loopback proxy deployments. Peer filtering alone does not establish transport security.
>
> 5. **Host edits remove the new destination’s key instead of the old destination’s key.**
>    `crates/ud-web/src/routes/monitoring.rs:353`
>    Cleanup passes the newly saved `spec` to `forget_host`. **Reproduced:** changing a destination retained its old key and deleted a preexisting key for the new destination. This can break another catalog host sharing that destination.
>    **Minimal fix:** reconcile trust using both previous and new specifications, preserving entries still referenced by other hosts. Invalidate pending enrollment state when the relevant host configuration changes.
>
> 6. **Concurrent `known_hosts` updates are neither serialized nor safely atomic.**
>    `crates/ud-adapters/src/enroll.rs:96`, `:124`
>    Every writer uses the same PID-derived temporary filename, with independent read/modify/write operations. Writers can truncate each other’s temporary file, lose unrelated entries, or fail renaming it. **Reproduced:** 16 concurrent installations produced one successful operation and retained only one new entry.
>    **Minimal fix:** serialize the entire read/modify/write transaction and use uniquely created private temporary files before atomic rename. Coordinate enrollment failure cleanup with the same synchronization.
>
> **Minor**
>
> 1. **Removing one hostname deletes other aliases on its line.**
>    `crates/ud-adapters/src/enroll.rs:111`
>    **Reproduced:** removing `one.example` from `one.example,two.example …` also removed `two.example`.
>    **Fix:** remove only the matching hostname, retaining remaining aliases; document the supported app-owned file grammar.
>
> 2. **The GUI cannot express several supported deletions.**
>    `crates/ud-web/static/app.js:86`
>    Blank fields are omitted, while the backend treats omission as preservation. Selecting “none” for an existing probe/upstream therefore leaves it unchanged; clearing an optional parent has the same problem.
>    **Fix:** distinguish unchanged fields from explicit removal and send `null` for removal.
>
> 3. **The custom-command warning does not identify the actual account and host.**
>    `crates/ud-web/templates/monitoring.html:149`
>    The warning is generic despite DESIGN requiring `{account}` and `{host}`. The corresponding test checks only the phrase “runs with the full rights of”.
>    **Fix:** show the selected record’s concrete execution context and test those values.
>
> **Designer’s calls and provenance**
>
> - The catalog reconstruction, parser revalidation, CAS saves, dedicated custom-command route, scope defaults, and preservation of noneditable notes/update plans are sound choices, subject to the trust-context findings.
> - Two-step enrollment, Rust SHA-256 fingerprints, fixed quoting/identity probes, and changed-key refusal are appropriate. Cleanup and concurrent persistence need correction.
> - Discovery’s fixed listings, output/count caps, deduplication, unsaved status, and acceptance revalidation are appropriate. Accepted records correctly remain outside scope. Shared suggestion validation is useful for M4, but currently validates upstream field names rather than complete upstream semantics; M4 must retain full catalog validation before persistence.
> - Scheduler separation, bounded monotonic waits, revision-time cutoff, DST handling, and checks-only capability are reasonable. Manual and scheduled checks use the same atomic running flag. The five-minute “scheduled” grace is a reasonable documented interpretation. Recording dispatch afterward leaves a crash window for repeating a check; durable at-most-once behavior is not established.
> - `same-origin` referrer policy is acceptable: the real browser form test passed while exact Origin enforcement remained active.
> - Proxy peer filtering is clearly described as limited password-authenticated operation, but the cookie configuration is defective.
> - Identity redaction is acceptable for the currently traced M1 flows: passwords, setup codes, and session identifiers are handled separately and are not intentionally passed into check output. It is not a guarantee that arbitrary custom-command output contains no secrets.
> - Inventory grouping, readiness-reason placement, and the channel explanation are reasonable.
>
> **Carried-forward condition:** channel provenance is satisfied by authenticated owner acceptance—with the channel displayed—and explicit terminal import. Custom-command provenance is **not fully satisfied**, for findings 2–3.
>
> **Checks performed**
>
> - Offline workspace tests: **235 reported passed, 0 failed, 2 ignored**. The initial run’s two browser tests returned early because their environment gate was unset.
> - Separately executed both browser tests: **2/2 passed**, headed on `DISPLAY=:1`, inside a network namespace with only loopback access.
> - Independent scratch reproductions: **5/5 confirmed the tested defects**, plus one successful synthetic custom-command import.
> - `cargo fmt --all -- --check`: passed.
> - `cargo clippy --workspace --all-targets --offline -j 4 -- -D warnings`: passed.
> - Diff whitespace check: passed.
> - The separate logging test passed.
>
> Existing tests discriminate several important guards, but do not cover concurrent throttle admission, proxy-to-cookie wiring, command-context changes, or concurrent key-file writes. The Argon2 test checks the algorithm identifier, not its parameters; inspected defaults are Argon2id with **19,456 KiB, two iterations, one lane**, and the password minimum is **12 characters**.
>
> **Limits and final state**
>
> No external network requests, real SSH connections, inference, live checks/discovery, deployment, upgrades, or pushes were performed. I read nothing under `~/.codex`, `~/.pi`, `~/.ssh`, or `~/.dsh`, and no credential, cookie, or key material. Synthetic fixtures were used throughout.
>
> The repository was not modified. Scratch build output was deleted; reproduction sources and logs remain in the designated scratch directory.
>
> - `git status --porcelain=v1`: empty
> - Branch: `main`
> - HEAD: `1f1375d6d0aea3a7ccc645ca80bb256094541773`

---

## Part 2 — Response matrix

No finding is disputed. Each fix was written test-first. The new guards
were mutation-checked: the guard was removed or reverted, and the
discriminating test failed.

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| I1 | Concurrent requests bypass throttling; setup hashes before checking | The throttle is now an admission gate shared by login, reauth and setup.<ul><li>An attempt reserves the single in-flight verification slot under the lock before any Argon2 work; concurrent attempts get 429.</li><li>An RAII `Attempt` releases the slot on every path.</li><li>Backoff is computed from the time verification finished.</li><li>Setup first checks cheaply that the code is unknown, used or expired, or that an owner exists, before any hashing. It then reserves the slot, hashes, and consumes the code atomically.</li><li>Setup outcomes never count towards the login lockout, so a stranger's wrong codes cannot lock the owner out.</li></ul> | `concurrent_wrong_logins_are_bounded` (20 parallel wrong passwords: at most 5 verified, the rest 429; mutation-checked), `setup_checks_the_code_before_hashing`; `setup_code_single_use_atomic` now accepts 403 or 429 for the loser | Resolved |
| I2 | A record edit relocates trusted custom commands | Trust is bound to the execution context.<ul><li>`CustomCommand.trusted_for` is stored as `custom_command_trusted_for`. Its value is `Catalog::execution_context(host)`: the host ID plus local, or ssh `user@host:port` and identity.</li><li>The trust route writes it, behind `RecentAuth` and acknowledgement.</li><li>A missing or different context means the runner does not run the command. It records `unknown` / `custom_trust_stale` and still checks upstream.</li><li>Monitoring shows *trust needs renewal*.</li><li>Any later record-host or host-destination edit voids the trust until the owner confirms again with a fresh password entry.</li></ul> | `custom_command_relocation_needs_retrust` (web: move with stale authentication, check runs nothing, re-trust needs reauth, new context recorded), `custom_command_with_stale_trust_context_is_not_run` (runner), `custom_command_trust_context_round_trips`, `execution_context_covers_account_destination_and_identity` | Resolved |
| I3 | Import accepts self-declared trust | `update-desk import-catalog` refuses any catalog containing a custom command and saves nothing. Custom commands can be trusted only through Monitoring. | `crates/update-desk/tests/import.rs`: `import_refuses_custom_commands` (the reviewer's `2000-01-01` case; the store stays empty), `import_accepts_built_in_templates` | Resolved |
| I4 | Proxy HTTPS gets insecure cookies | New `ud_web::public_config(bind, tls, proxy, origin)`; `main` uses it.<ul><li>The origin must be `scheme://host[:port]` with no path.</li><li>Trusted-proxy mode requires an explicit `https://` origin.</li><li>An `https` origin with neither TLS nor a proxy is refused.</li><li>`secure_cookies` follows the browser-facing scheme, so cookies are `Secure` with the `__Host-` prefix behind an HTTPS proxy.</li></ul> | `public_origin_decides_cookie_security` | Resolved |
| I5 | Host edit removes the wrong key | `forget_host` now receives the previous specification. It clears that host's recorded key and identity and any pending enrollment for it. It removes the old destination's `known_hosts` entry only if no host in the saved catalog still uses that destination. Deleting a host follows the same rule. | `host_destination_change_removes_only_the_old_key`: old key removed, a shared destination kept, a pending enrollment voided, and deleting the other host keeps the entry still in use; mutation-checked | Resolved |
| I6 | Concurrent `known_hosts` writes race | A process-wide lock covers each whole read-modify-write; the instance lock excludes other processes. Writes go through a uniquely named temporary file (`create_new`, mode 0600, retried on collision), then sync and an atomic rename. A failed write removes only its own temporary file. Enrollment cleanup uses the same functions, so the same lock. | `concurrent_known_hosts_installs_keep_every_entry` (16 threads on a barrier: all entries kept, no leftovers; with the lock removed it fails 3 of 3 runs) | Resolved |
| m1 | Removing a host drops its aliases | `without_pattern` removes only the matching name from a line's comma list and drops a line only when no names remain. The supported file grammar is documented in `enroll.rs`: plain names, `name[,name…] type key`. | `removing_a_host_keeps_its_aliases` | Resolved |
| m2 | The GUI cannot remove a probe, upstream or parent | The record form now sends `installed: null`, `upstream: null` and `parent: null` when "none" is chosen or the field is cleared; the API already treated `null` as removal. | Headed Chromium QA: setting `example-cli-plugin` to probe "none", upstream "none" and kind app with no parent saved and displayed "none" | Resolved |
| m3 | The warning does not name account and host | The custom-command form selects a record. Its warning reads "This command runs with the full rights of {account} on {host}": the SSH user and host, or for a local host the observed account, otherwise "the account running Update Desk", on "{id} (this machine)". It follows the selection. | `custom_command_warning_names_account_and_host` (`deploy on demo-remote.example`); headed QA checked both the remote and the local wording | Resolved |

### Notes on the designer's-call assessments

- **Suggestion upstream semantics.** Agreed. M4's assistant suggestions must
  still pass full catalog validation before anything is saved. Accept
  already rebuilds and re-parses the whole catalog.
- **Scheduler crash window.** If the process dies after a check is
  dispatched but before the instant is recorded, the same instant can run
  again. This is accepted as a documented limitation for M1, where only
  checks run, and is noted in PLAN Task 8. Durable at-most-once behaviour
  is not claimed.
- **Identity redaction.** Agreed: it holds for the traced M1 flows, and the
  output of custom commands is the owner's responsibility until the secret
  store and redactor arrive in Task 13.

**State after the responses:** 248 workspace tests pass, plus 2 browser
tests when `UD_PLAYWRIGHT_NODE` is set. Clippy and fmt are clean.
