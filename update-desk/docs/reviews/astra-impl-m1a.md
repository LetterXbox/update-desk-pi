# GPT-6 Astra implementation review M1-A: findings and responses

- **Review:** GPT-6 Astra, independent review M1-A of PLAN Tasks 1–4,
  2026-10-23. This was a fresh round, given the standing brief, the design
  and gate review history, and the owner decisions.
- **Reviewed:** `cf8371a..a8c085b` (commits `94202e8`, `4f8f47a`, `d3e9121`
  and `a8c085b`). The reviewer reported a clean checkout and an unchanged
  HEAD at the end.
- **Verdict:** changes required. 0 Critical, 7 Important, 3 Minor. Eight of
  the findings were reproduced in the reviewer's scratch experiments; the
  GitHub pagination finding (7) came from code inspection.
- **Responses:** Opus 5.5, in the same commit as this file.

Part 1 reproduces the review text unchanged, except for one edit: a link to
the reviewer's scratch directory under the local home directory is replaced
by the words *the reviewer's scratch directory*. Paths in the review are
relative to `update-desk/crates/` at `a8c085b`. Part 2 is the response
matrix. "Resolved" is the author's claim until a later round agrees.

---

## Part 1 — Review text (M1-A)

> **Verdict: Changes required. M1-A is not accepted yet.** The baseline suite passes, but independent checks reproduced correctness and security gaps.
>
> Paths below are relative to `update-desk/crates/`.
>
> **Critical**
>
> None found within this review’s scope.
>
> **Important**
>
> 1. **Parsed evidence bypasses redaction.**
>    `ud-adapters/src/runner.rs:78–109`
>    Only raw output and `target` are redacted. `parsed_version`, release versions/tags and `observed_path` reach SQLite unchanged. I reproduced a synthetic secret returned as an npm version: the raw evidence was redacted, but the published observation retained the secret.
>    **Minimal fix:** sanitize every externally derived observation field before persistence. If redaction changes a version, make that evidence unusable for comparison rather than treating the replacement as a version. Extend the storage scan test to secrets inside parsed fields.
>
> 2. **Metadata-only evidence can claim “No newer in channel.”**
>    `ud-core/src/status.rs:96,337`
>    `MetadataOnly` is usable for comparison, and the final branch does not require `Verified`. A metadata version equal to the latest release produces this status even though installed files were never verified. This contradicts DESIGN 3.3. Reproduced.
>    **Minimal fix:** require verified installed evidence before returning `NoNewerInChannel`, including the digest equality branch. Preserve metadata-only explanatory information.
>
> 3. **Digest comparison ignores channel/pin restrictions; readiness also accepts rows without an eligible candidate.**
>    `ud-core/src/status.rs:301–318,423`
>    The digest branch filters only yanked/invalid releases. I reproduced a digest tagged `latest` being offered for a record following `production`, despite an equality pin to another digest. It was approval-ready with `latest_eligible == None`. Separately, installed `3.5.0`, pin `>=3,<4`, and upstream containing only `4.0.0` also became approval-ready.
>    **Minimal fix:** apply channel and constraint eligibility to digests, populate the distinct version values, and require an eligible update target for readiness. `MajorReview` alone must not establish selectability.
>
> 4. **Probe fingerprints omit part of the execution context.**
>    `ud-core/src/catalog.rs:700–709`; `ud-store/src/revisions.rs:76`; `ud-adapters/src/runner.rs:147`
>    The destination fingerprint contains host ID and `user@host:port`, but omits SSH identity. Changing the identity leaves `probe_rev` unchanged—reproduced. Different keys can select different forced commands or environments, so an old in-flight result remains publishable after this edit.
>    Registry consistency also needs enforcement: saving fingerprints uses the built-in registry, execution accepts a separate `CheckContext.registry`, and stored fingerprints are not refreshed merely because a new binary ships changed registry definitions.
>    **Minimal fix:** fingerprint the complete relevant transport/probe context and bind execution to that captured definition. Reconcile registry changes before publishing or starting checks.
>
> 5. **SSH compatibility checking is not an enforced prerequisite.**
>    `ud-adapters/src/transport/ssh.rs:115–126,162`
>    `new` and `find` construct usable transports without calling `ssh_compat_check`; `run` does not require its result. I reproduced successful fake-SSH execution after that executable explicitly failed compatibility checking.
>    **Minimal fix:** make successful compatibility validation part of production construction, bound to the executable subsequently used. Keep any unchecked constructor test-only. Add a test proving a failed check prevents transport execution.
>
> 6. **Concurrent evidence writers collide on the same temporary filename.**
>    `ud-store/src/lib.rs:193–203`
>    Writers of identical output share `.<sha>.tmp`. Both can pass the existence check, then truncate/write/rename the same file. My concurrent experiment produced an error in **1 of 24 writes**. In the runner, this prevents the corresponding observation from being appended, potentially leaving an older success published.
>    **Minimal fix:** use unique, exclusively created temporary files and atomically publish the completed content-addressed file. Handle an already-published identical destination as success.
>
> 7. **GitHub’s first page is treated as a complete release set.**
>    `ud-adapters/src/upstream/github.rs:13`; `ud-adapters/src/upstream/mod.rs:86`
>    The adapter requests 100 releases and ignores pagination. A higher or eligible version on a later page is omitted, yet the result is marked `Fetched` and can support `NoNewerInChannel`. This finding is from code inspection, not live API traffic.
>    **Minimal fix:** follow same-origin pagination within explicit aggregate limits, or mark truncated results incomplete and prohibit definitive comparisons/readiness.
>
> **Minor**
>
> 1. **Existing file permissions are not enforced.**
>    `ud-store/src/lib.rs:89–97`
>    `.mode(0o600)` applies only when creating a file. I reopened a state directory containing a `0644` database; opening succeeded and the database remained `0644`. Existing evidence files are similarly accepted without checking their mode. The `0700` parent limits immediate exposure, but the stated file-mode contract is unmet.
>    **Minimal fix:** validate or tighten existing file permissions, with reopening tests.
>
> 2. **Runner scope can differ from the recorded scope revision.**
>    `ud-adapters/src/runner.rs:206`
>    `begin_check` captures `scope_rev`, but the runner subsequently reads the latest scope. A concurrent scope save can therefore change which records execute while observations still identify the earlier revision.
>    **Minimal fix:** load scope by `h.scope_rev`, or return its immutable contents with the check handle.
>
> 3. **Some boundary tests do not discriminate the claimed guard.**
>    `ud-adapters/tests/upstream.rs:286`: the oversized string response supplies a content length; removing the streaming accumulation cap would still leave this test passing. Add an oversized chunked response without `Content-Length`.
>    `ud-adapters/tests/local.rs:111`: the timeout test checks return time/classification, not descendant termination. Removing `killpg` can still pass because timeout drops the pipe readers. Add an observable descendant-liveness assertion and cleanup.
>    The redaction test also places its secret outside the parsed version, explaining why finding 1 escaped its whole-directory scan.
>
> **Designer’s calls**
>
> | Call | Assessment |
> |---|---|
> | Executing probes are `verified`; package metadata is `metadata_only` | Sound as an evidence classification. It must retain the stricter display/readiness distinction in finding 2. “Verified” remains a probe result, not executable authenticity proof. |
> | Draft scope covers nothing; checks require saved scope | Sound and conservative. |
> | `Not monitored` status | Sound; its position after Excluded/Self-managed is appropriate. |
> | `Major — review` outranks `Update available` | Sound display priority. It must not independently confer readiness. |
> | Opaque and digest semantics | Opaque’s conservative non-comparable display is sound. Digest equality/difference is sound for one correctly selected tag, but the implementation must honor channel/pin restrictions. |
> | Per-observation clock-suspect rule | Sound for the affected-row interpretation of DESIGN 3.5, provided decision time is sampled after blocking work. |
> | Example uses `npm_global_version` | Sound. Shipping only reviewed real programs is preferable, and the example must remain visibly metadata-only. |
>
> The additional “saved channel means confirmed” call is reasonable **provided future owner acceptance/import routes enforce that provenance**. Custom-command trust fields currently validate syntax; recent authentication remains a later owner-route responsibility.
>
> **Checks performed**
>
> - Compared `cf8371a` through `a8c085b`; read the required requirements, design sections, plan constraints and Tasks 1–4 notes.
> - `cargo test --offline --workspace`: **133 passed, 0 failed, 1 ignored helper**, which the instance-lock test invokes as a child process.
> - `cargo clippy --offline --workspace -- -D warnings`: passed.
> - `cargo fmt --check`: passed.
> - **Eight scratch reproductions** confirmed the behaviors described above. Their assertions deliberately demonstrate current incorrect behavior. Files remain in the reviewer's scratch directory.
>
> The start-order publication tests meaningfully distinguish newer failures from older successes. Catalog parsing rejects unknown template fields, registry capability misuse and unmatched owner-path basenames. Assistant rechecks reject custom commands. For validated destinations, SSH argv ordering and POSIX argument quoting match the documented construction. Exit-255 classification remains conservative failure classification; stderr cannot prove whether the remote program itself returned 255.
>
> HTTP code implements same-origin redirects, a streaming body cap, timeout and disabled ambient proxies. The normalization/omission allowances in `ssh -G` checking are reasonable for the tested OpenSSH client; the missing enforcement is finding 5.
>
> Most interface changes are explicitly documented in the PLAN Done notes. The unchecked SSH construction, execution/fingerprint mismatch and scope-revision mismatch are not documented acceptable deviations.
>
> **Limits**
>
> No real SSH connection, external network request, inference, upgrade, deployment or push was performed. No prohibited credential directories were read. This was not a full-history publication/privacy audit or verification of later milestones. Repository source was not modified; builds produced ignored artifacts.
>
> **Final repository state**
>
> - Branch: `main`
> - HEAD: `a8c085b0d788a4a2846289a9f099173d9f082517`
> - `git status --short` and full porcelain status: empty
> - Working-tree and staged diffs: empty

---

## Part 2 — Response matrix

No finding is disputed. Each fix was written test-first. Where a test could
pass with its guard removed, a mutation check confirmed it discriminates:
the guard was removed and the test re-run. The mutation-checked guards are
the evidence temporary-file naming, `killpg`, the streaming body cap and the
SSH compatibility enforcement.

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| I1 | Parsed fields bypass redaction | `runner::sanitize` redacts every externally derived field before storage: version, releases and tags, observed path, error class, target and adapter. A version that needed redaction is dropped rather than stored redacted, and an installed observation then becomes `unknown` / `redacted_version`. A release whose version needed redaction is dropped; a tag that needed redaction is removed from its release. | `parsed_fields_redacted_before_storage`: secret as the npm version, as a release version and as a dist-tag; whole-state-directory scan, database included | Resolved |
| I2 | Metadata-only can claim *No newer in channel* | *No newer in channel* now requires `verified` installed evidence, in both the ordered and digest branches. Otherwise the row is *Can't verify — installed: Version read from package metadata only (no newer release found, …)*. *Update available* from metadata stays possible; DESIGN 3.3 and the mockup show it as not selectable. | `metadata_only_never_no_newer` | Resolved |
| I3 | Digest ignores channel/pin; readiness without an eligible target | `version::eligible` handles `docker_digest`: the channel filter and pin apply, and a channel must name exactly one digest. A new `RowStatus.eligible_update` is set only when the latest eligible version is newer (ordered) or different (digest). `approval_ready` requires it; *Major — review* without one returns the new `NotReady::OutsidePinOnly`. | `digest_respects_channel_and_pin`, `digest_eligibility_uses_channel_and_pin`, `major_only_is_not_approval_ready`, `major_review_with_in_pin_update_is_ready_for_the_in_pin_target` | Resolved |
| I4 | Fingerprint omits identity; registry not bound | (a) The installed-probe fingerprint now covers the whole host table except the display name: transport, user, host, port and identity. (b) `reconcile` recomputes the current catalog's fingerprints with this build's registry, at `Store::open` and inside `begin_check`'s transaction; any difference adds a `system` catalog revision with the same sources, so evidence for changed probes stops being published. (c) `CheckContext.registry` is removed; the runner uses the built-in registry and refuses a record whose fingerprint no longer matches the one stored for the check's catalog revision. | `probe_spec_changes_only_with_the_probe` (identity changes it, a rename does not), `registry_change_reconciled_before_check`, `registry_change_reconciled_on_open` | Resolved |
| I5 | SSH compatibility not enforced | `SshTransport::new` is removed. `SshTransport::checked(ssh, …)` runs `ssh_compat_check` on that exact executable, and `find` resolves `ssh` and calls `checked`. No unchecked constructor exists. Test fakes answer `-G` with a complete configuration. | `incompatible_ssh_yields_no_transport`, `missing_ssh_yields_no_transport`; mutation-checked | Resolved |
| I6 | Evidence temp-file collision | Each writer creates a unique temporary file (`create_new`, pid and counter in the name), writes and syncs it, then renames it atomically. Concurrent writers of identical content each rename a complete copy. A failed write removes its temporary file. | `concurrent_identical_evidence_writes_all_succeed`: 16 threads on a barrier, 8 rounds of 2 MiB new content. The old shared-name code fails it on 3 of 3 runs. | Resolved |
| I7 | GitHub first page only | `fetch_github` follows `Link: rel="next"` up to `GITHUB_MAX_PAGES` (10, i.e. 1,000 releases), same origin only. More pages than that gives `fetch_failed` / `truncated`; a cross-origin next link gives `fetch_failed` / `cross_origin_next`. A partial list is never `fetched`. | `github_follows_pagination`, `github_too_many_pages_is_incomplete`, `github_cross_origin_next_link_refused` | Resolved |
| m1 | Existing file modes not enforced | `Store::open` sets an existing `instance.lock`, `desk.db`, `-wal`, `-shm` and every evidence file to 0600, and `evidence/` to 0700. A non-regular file in those places is refused. | `existing_state_files_are_tightened_on_open` | Resolved |
| m2 | Runner reads latest scope | New `Store::scope_at(rev)`; the runner selects records with the scope revision recorded at `begin_check`. | `scope_at_returns_the_recorded_revision`, `scope_saved_during_check_does_not_change_its_records` | Resolved |
| m3 | Non-discriminating tests | Added a chunked oversized body with no `Content-Length`. Added a timeout test that records the grandchild's PID and asserts it is gone; it cleans up if the grandchild survives. The redaction test now covers parsed fields (I1). | `oversized_chunked_body_capped`, `timeout_kills_descendants`; both mutation-checked | Resolved |
| — | Saved channel means confirmed, if acceptance and import routes enforce provenance; custom-command recent authentication is the owner route's job | Agreed. Carried to Tasks 6–7: suggestion acceptance and import are owner-session routes, and saving a custom command needs recent authentication. | Task 6 and Task 7 tests | Open (later tasks) |

Also fixed while answering: a `Text file busy` (ETXTBSY) flake in the
process tests. A concurrently forked test child can inherit this process's
write handle to a script about to be executed. The test helpers now write
executables through a short-lived `cp`. Five consecutive full runs of
`ud-adapters` were clean.

**State after the responses:** 152 workspace tests pass (one ignored helper),
and clippy and fmt are clean.
