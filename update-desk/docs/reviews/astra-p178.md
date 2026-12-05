# GPT-6 Astra review P178: Task 27 Part D2b, fixes for review P177

- **Review:** GPT-6 Astra, round P178 (2026-11-06), in its own worktree,
  of `git diff 4f89326..c023da3`: the fixes for review P177 of PLAN M8
  Task 27 Part D2b. They add distinct, checked npm configuration files and
  a fail-closed Compose input preflight. `compose-pull` and `compose-up`
  must carry the backup's effective-configuration hash. Conflicting
  canonical image assignments are refused, Docker references are
  normalized, and an oversized report is a named refusal. Under the
  owner's one-day exception (2026-11-06) the fixes were written by a
  separate GPT-6 Astra session. Part D2c, Part E, Tasks 27b and 28 and
  the open owner question on systemd 257's own targets were out of scope.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with one finding (P178-C1) and
  non-blocking notes. P177-C1, C3, C4 and the oversized-report note were
  found closed; P177-C2 stayed open as P178-C1. No private operational
  material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`c023da3`.

---

## Part 1 — Review text (P178)

> **CHANGES REQUIRED**
>
> P177-C1, C3, C4 and the oversized-report note are closed by code inspection. P177-C2 remains open because `.env` can still control execution outside the hashed Compose model.
>
> 1. **P178-C1 — High: `.env` control variables can make `up` remove containers outside the selected services.**
>
>    References: update-desk/crates/ud-root/src/compose_inputs.rs:336; update-desk/crates/ud-root/src/docker.rs:108; update-desk/crates/ud-root/src/docker.rs:346; update-desk/crates/ud-root/src/docker.rs:549; update-desk/docs/DESIGN.md:8546.
>
>    The preflight checks `.env` ownership, size and readability, then discards its contents. Compose receives that file unchanged. Clearing the inherited environment does not prevent Compose from loading its own control variables from this explicit env file.
>
>    **Failure scenario:** a secure, root-owned sibling `.env` contains `COMPOSE_REMOVE_ORPHANS=true`. The project has a selected `web` service and an older, still-running orphan container from a removed service. Backup covers `web`; its status query does not inventory the orphan. `compose-up` subsequently runs `up -d --no-deps web`, and Compose’s orphan-removal setting permits removal of the unrelated container. `--no-deps` does not disable orphan removal. Restore uses the same env-file path and has the same exposure.
>
>    This variable need not appear in `docker compose config --format json`, so the hash comparison passes. Changing only this unused interpolation variable after backup can also leave the hash unchanged. Thus the hash binds the rendered model, but not all controls governing its execution.
>
>    **Suggested fix:** deterministically reject or neutralize execution-control variables from dotenv inputs before Compose runs. Audit `COMPOSE_*` and relevant `DOCKER_*` controls against the explicit arguments and intended local-daemon/service scope. Merely hashing `.env` would not make an initially enabled out-of-scope operation acceptable. Add coverage for orphan preservation during both update and restore, including a control-variable-only change between backup, pull and up. Update DESIGN’s binding claim accordingly.
>
> **Non-blocking notes**
>
> - **Npm — C1 closed.** The distinct paths avoid npm 11’s duplicate-source rejection. Global mode skips project `.npmrc`; CLI configuration selects the user/global sources and prefix; inherited `npm_config_*` and `HOME` are cleared. Without `HOME`, npm uses the executing account’s home, with the usual `.npm` cache. That cache is not another npmrc source. Builtin configuration remains part of the trusted installation, as documented. References: update-desk/crates/ud-root/src/npm.rs:59; update-desk/crates/ud-root/src/systemd.rs:31; /usr/lib/node_modules/npm/node_modules/@npmcli/config/lib/index.js:318; /usr/lib/node_modules/npm/node_modules/@npmcli/config/lib/index.js:570; /usr/lib/node_modules/npm/node_modules/@npmcli/config/lib/index.js:676; /usr/lib/node_modules/npm/node_modules/@npmcli/config/lib/index.js:765.
>
> - **YAML preflight:** I found no concrete external-loader bypass through the examined anchors, merge keys, flow collections, quoting, escapes, document markers, tabs, BOM, duplicate keys, comments or block scalars. One qualification: `pair()` imposes no implicit-key length limit. An otherwise permitted environment mapping with a key exceeding YAML’s 1,024-character simple-key limit can pass preflight and reach Compose’s parser rejection. This fails closed operationally, but weakens the documented promise of rejecting unsupported syntax before Docker. Reference: update-desk/crates/ud-root/src/compose_inputs.rs:88.
>
> - **Configuration hash:** the current dependency configuration gives sorted JSON object keys; parsing and reserialization remove whitespace and object-order differences. Both pull and up independently compare against the signed backup hash, including up after pull. This is not general semantic canonicalization: array order and representation changes remain significant. Real supported-version stability still needs the documented validation. References: update-desk/crates/ud-root-proto/src/kinds.rs:233; update-desk/crates/ud-adapters/src/root.rs:979; update-desk/crates/ud-root/src/docker.rs:346.
>
> - **Image identity — C3/C4 closed for the supported subset.** Conflicting assignments are rejected before tagging and during stored-report validation. Default registry, `library/`, default tags and tag-plus-digest handling cover the original collision; reserved checks use normalized references. Additional Hub endpoints, host-case folding and default-port spellings are conservative equivalences, not exact daemon-local tag identity. The fake shares the production normalizer, so it cannot independently establish compatibility. References: update-desk/crates/ud-root-proto/src/kinds.rs:139; update-desk/crates/ud-root/src/docker.rs:443; update-desk/crates/ud-root-proto/src/reply.rs:685.
>
> - **Oversized report — closed.** The complete serialized outcome is checked against the persistence limit and replaced with `compose_report_too_large`; the added test checks its durable retrieval. References: update-desk/crates/ud-root/src/docker.rs:319; update-desk/crates/ud-root/tests/root_ns.rs:11381.
>
> - I found no additional regression in the reviewed changes to Parts A–D2a, or private operational material in the additions. The fakes’ scripted configuration output does not validate real YAML/dotenv behavior. The documented installer, npm lifecycle, Compose compatibility, daemon persistence and cancellation checks remain appropriate VM-stage work; they do not close P178-C1.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

The finding and the note are accepted and fixed. DESIGN 14.4 *As built
(Part D2b)* and PLAN Task 27's *Review P178* entry record each change,
the full list of refused control keys and the reasons. The systemd 257
rule is unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P178-C1 `.env` control variables can make `up` remove containers outside the selected services | The preflight now parses the dotenv file with a bounded, literal ASCII subset; any syntax outside it is refused. Every `COMPOSE_*` and `DOCKER_*` key, compared case-insensitively, and a further set of runtime and CLI control keys from a source audit are refused as the new `compose_env_control` before Compose runs. The audit read Compose v2.33.1, its compose-go v2.4.8, Docker CLI v28.0.0 and the CLI documentation. Update and restore also pass `--remove-orphans=false`, which that source shows overrides the environment default. The signed `config_sha256` now binds the effective model together with the exact dotenv bytes, or their absence, distinct from an empty file. The root-only manifest keeps those bytes, and the preflight is compared before and after evaluation. An unused-variable or comment-only edit after the backup is now refused even when the model is unchanged. Tests model orphan removal: as a positive control without the flag, then orphans preserved through both update and restore. Further tests refuse control keys and ambiguous input, and changes after the backup and after the pull. DESIGN's binding claim is corrected. | `ud-root/src/compose_inputs.rs`, `ud-root/src/docker.rs`, `ud-root-proto/src/{kinds,reply}.rs`, `ud-root/src/bin/stub.rs`, `docs/DESIGN.md`, tests |
| Note: no implicit-key length limit in `pair()` | A simple key longer than YAML's 1,024-character source limit is refused; tests cover the boundary. | `ud-root/src/compose_inputs.rs`, tests |
| Other notes (npm, the YAML preflight otherwise, the hash, image identity, the oversized report) | No change: found closed. The hash is stable over whitespace and key order, not a general semantic canonical form. Real-version stability stays a VM-stage check. | — |

### Notes

- **Designer's calls:**
  - the literal dotenv subset and its bounds;
  - reserved control namespaces compared case-insensitively, with conservative runtime guards;
  - an explicit `--remove-orphans=false`;
  - a domain-separated JSON binding in which an absent file differs from an empty one;
  - counting key length over the source span.
  No dependency was added.
- **Changed test expectations:** the `up` argv now carries the explicit flag, and the hash fixtures include the dotenv bytes. The tests for Parts A to D2a are unchanged.
- **A test-isolation fix (Opus 5.5).** Verifying on the build host, one workspace run failed `a_removal_has_one_bound`, a D2a test: the wrapper refused `/usr/bin/env` as `insecure_path`. Two reruns of the root-ns suite passed. The cause is in `action_runs_with_the_fixed_environment_despite_the_manager`, a Part B test. Each test root hard-links one shared copy of `env`, and that test made it group-writable for a moment. That changed the shared inode's mode, so any root running at the same time saw an insecure `env`. The test now replaces its link with a private copy first, as the D2b executable-ownership tests already do. No assertion changed. The other mode changes on shared fixtures were checked: the `perl` case already removes its link first.
- **Residuals:** a Compose backup made before this change, with a model-only hash, needs a fresh backup. None exists outside tests.
- **VM stage** gains the installed version's control audit, real dotenv and flag behaviour, and orphan preservation.
- The writing session read the public Compose, compose-go and Docker CLI sources it cites from downloaded copies kept outside the repository; nothing from them was run or committed.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 53-pattern hook scan and the privacy scan; all were clean. After the isolation fix, Opus 5.5 reran on the build host:
- fmt clean;
- `cargo clippy --locked --workspace --all-targets -- -D warnings` clean;
- `cargo test --locked --workspace --no-fail-fast`: 1760 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 218 root-ns tests ran through `bwrap` and passed, none skipped.

The fix touches only a test, so the release scan stands. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
