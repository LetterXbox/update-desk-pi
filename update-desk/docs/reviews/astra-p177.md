# GPT-6 Astra review P177: Task 27 Part D2b

- **Review:** GPT-6 Astra, round P177 (2026-11-06), in its own worktree,
  of `git diff 30a7a02..4f89326`: PLAN M8 Task 27 Part D2b, the wrapper's
  `npm-global`, `compose-status`, `compose-pull` and `compose-up`, the
  compose backup image tag and kept-image check, the fixed `npm` and
  `docker` executables and the desk's signer limits for both kinds.
  Under the owner's one-day exception (2026-11-06) the change was
  written by a separate GPT-6 Astra session; the reviewer was told so and
  asked to review it as strictly as any other. Part D2c, Part E, Tasks
  27b and 28 and the open owner question on systemd 257's own targets
  were out of scope. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required**, with four findings (P177-C1 to C4)
  and non-blocking notes. No private operational material was found.
- **Responses:** GPT-6 Astra (the writing session) made the fixes; Opus
  5.5 verified and recorded them, in the commit that adds this file.

Part 1 reproduces the review text unchanged. Line numbers refer to
`4f89326`.

---

## Part 1 — Review text (P177)

> **CHANGES REQUIRED**
>
> 1. **P177-C1 — High: npm’s two configuration overrides cause startup failure.**  
>    References: update-desk/crates/ud-root/src/npm.rs:76; update-desk/crates/ud-root/src/bin/stub.rs:803. Installed-source evidence: /usr/lib/node_modules/npm/node_modules/@npmcli/config/lib/index.js:570 and :766.
>
>    Both `--userconfig` and `--globalconfig` name `/dev/null`. npm’s configuration loader loads user configuration first, then rejects loading the same source as global configuration: `double-loading config "/dev/null" as "global"`. Consequently, the install fails before installing the requested package. This is established by source inspection of installed npm 11.19.0, without executing it.
>
>    The fake ignores these flags and manufactures the installed package, so the argv assertion endorses a command the real loader rejects.
>
>    **Suggested fix:** use distinct, fixed, root-controlled empty configuration files and check their ownership and contents. Add configuration-loader compatibility coverage, including an offline check with the supported real npm version during authorized validation.
>
> 2. **P177-C2 — High: unchecked Compose include/extends inputs can determine privileged execution.**  
>    References: update-desk/crates/ud-root/src/docker.rs:106, :120, :142 and :306.
>
>    `config()` checks the primary Compose file, its sibling `.env`, and service `env_file` entries. It does not validate files consumed through `include:` or `extends.file`, or their additional interpolation inputs. Compose evaluates those inputs before the wrapper examines the resulting JSON.
>
>    For example, a root-owned primary file can extend a service from a deployment-user-writable YAML file. After backup, that user changes the referenced service’s image, privileges or host mounts. `compose-up` accepts the newly resolved configuration and starts it through the root Docker daemon: the requested service name still matches, and this path never compares against the saved configuration. Restore’s later equality check cannot prevent that execution.
>
>    The documented limitation on restoring arbitrary include/extends inputs does not establish ownership of inputs that control execution.
>
>    **Suggested fix:** reject these constructs until supported, or recursively validate and cover every configuration input before evaluation and mutation. Include interpolation files and remote references in that policy. Add refusal tests for writable referenced files and changes between backup and execution.
>
> 3. **P177-C3 — High: backup accepts image-reference conflicts that its restore cannot reproduce.**  
>    References: update-desk/crates/ud-root/src/docker.rs:375, :394, :487 and :500.
>
>    Backup checks image consistency within each service, but not across services sharing an image reference. Suppose `web` and `worker` both specify `demo/app:stable`, while their existing containers run different image IDs after an earlier selective update. Both services pass backup and receive distinct kept tags.
>
>    Restore then tags both saved IDs as `demo/app:stable`; the last assignment wins. The subsequent combined `up` cannot restore both original images. Verification detects the mismatch only after mutation, although the incompatibility was knowable before accepting the backup.
>
>    **Suggested fix:** before tagging or committing, map canonical image references to saved image IDs and refuse conflicting assignments. Repeat that validation when opening restore material. Test multiple services with different inspect results, including equivalent reference spellings.
>
> 4. **P177-C4 — Medium: Docker reference aliases bypass the reserved backup-repository exclusion.**  
>    References: update-desk/crates/ud-root-proto/src/kinds.rs:138; update-desk/crates/ud-root/src/docker.rs:487; update-desk/crates/ud-root/src/bin/stub.rs:855.
>
>    The exclusion only rejects strings starting with `update-desk-backup/`. It accepts `docker.io/update-desk-backup/<item>/<service>:<run>`, which Docker resolves to the same repository as the generated unqualified backup tag.
>
>    A service using that accepted alias can therefore cause restore to retag another backup’s reserved name. If its saved container image differs from the image currently held by that tag, restore destroys the other backup’s retention reference. The fake treats reference strings as independent JSON keys and misses this aliasing.
>
>    **Suggested fix:** normalize Docker references before checking the reserved namespace and detecting collisions. Reject equivalent qualified spellings, and make the relevant fake tests model canonical reference identity.
>
> Non-blocking notes:
>
> - The signer’s own-package target/pin checks, exact other-package evidence binding, pending-coverage refusal, and Compose file/service restrictions are explicit. Decision 40’s lifecycle-script authority remains honestly documented.
> - P176’s multiple-stranger and cleanup-failure precedence cases are present for backup and restore. The new `probe-sync` fault remains feature-gated; I found no unrelated production change to D2a’s path algorithm.
> - Fixed executable checks and cleared inherited environment address direct executable substitution, inherited `DOCKER_CONFIG`, and inherited `npm_config_*`. These protections do not resolve P177-C2’s file-based inputs.
> - Image sizes are deduplicated by image ID and included in subsequent manifest budget calculations. Captures and subprocesses have bounds. However, the permitted container/binding counts can produce a report exceeding the 512 KiB outcome limit; consider returning an explicit bounded refusal instead of failing outcome persistence at update-desk/crates/ud-root/src/state.rs:342.
> - The tests exercise argv, ownership refusals, absent-path restoration and several failure outcomes. They do not establish real npm configuration loading, Compose dependency-input behavior, or Docker reference normalization. The documented orphan-tag/partial-prune residues and remaining VM checks remain relevant. I found no private operational material in the reviewed additions.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (GPT-6 Astra, writing session; recorded by Opus 5.5)

All four findings and the oversized-outcome note are accepted and fixed.
DESIGN 14.4 *As built (Part D2b)* and PLAN Task 27's *Review P177* entry
record each change and designer's call. The systemd 257 rule is
unchanged and still awaits the owner.

| Finding | Response | Where |
|---|---|---|
| P177-C1 npm's two configuration overrides cause startup failure | npm now gets two distinct, fixed, empty user and global configuration files. At admission and again in the step, each must be a regular file, root-owned, not writable by group or others, and empty. The fake npm rejects identical user and global sources, as npm 11's loader does, and a test covers it. The installed npm 11 loader was inspected and exercised on its configuration alone, with no install and no network: the prefix, cache, lifecycle scripts (run, per decision 40) and audit, fund and update-notifier settings match the argv and the fixed environment. Installing the two files is Part E's install bundle. | `ud-root/src/npm.rs`, `ud-root/src/checks.rs`, `ud-root/src/bin/stub.rs`, `docs/DESIGN.md`, `docs/PLAN.md`, tests |
| P177-C2 Unchecked Compose include and extends inputs can determine privileged execution | A bounded, fail-closed preflight reads the primary Compose file before Compose evaluates anything. It refuses `include:`, an `extends` with a `file:`, remote or interpolated `env_file` paths, the other file loaders it found, and any syntax outside a restricted ASCII YAML subset. An `extends` within the same file is supported. Compose is given an explicit project and env-file arguments, so it discovers no inputs implicitly. `compose-pull` and `compose-up` must carry the hash of the effective configuration confirmed at backup. The wrapper compares the current effective configuration with it before either changes anything, including the `up` after a pull. Tests: an include, a cross-file extends, a writable referenced file refused before Docker runs, and a configuration changed after the backup. | `ud-root/src/compose_inputs.rs` (new), `ud-root/src/docker.rs`, `ud-root-proto/src/{kinds,verb,reply}.rs`, `ud-adapters/src/root.rs`, tests |
| P177-C3 Backup accepts image-reference conflicts that its restore cannot reproduce | Before any backup tag or commit, each canonical image reference is mapped to its saved image ID, and conflicting assignments are refused. The same check runs when restore material is opened. Tests cover several services with different inspect results, including equivalent spellings of one reference. | `ud-root/src/docker.rs`, tests |
| P177-C4 Docker reference aliases bypass the reserved backup-repository exclusion | References are normalized by Docker's rules before the reserved-namespace and collision checks: the default registry and its aliases, `library/` for single-name images, lowercase hosts, the default tag and digests. Every equivalent spelling of `update-desk-backup/…` is refused. The fake now models canonical reference identity. | `ud-root-proto/src/kinds.rs`, `ud-root/src/docker.rs`, `ud-root/src/bin/stub.rs`, tests |
| Note: oversized outcomes | A `compose-status` report over the outcome limit becomes a durable `compose_report_too_large` refusal, with no partial facts. | `ud-root/src/docker.rs`, `ud-root-proto/src/reply.rs`, tests |
| Other notes | No change: the signer's limits, the P176 precedence tests, the fixed executables and the bounds were found sound. | — |

### Notes

- **Designer's calls:**
  - the fixed npm configuration file names;
  - a restricted YAML subset and bounds for the Compose preflight, with no new dependency;
  - refusal of the further input loaders found beyond `include:` and cross-file `extends`;
  - explicit Compose project and env-file arguments;
  - the complete effective-configuration hash carried in the request, the coverage and the manifest;
  - a conservative set of Docker Hub endpoint aliases, and a supported subset of the reference grammar;
  - refusing an oversized report whole.
- **Changed test expectations:** the D2b tests for npm's configuration arguments, Compose's project and env arguments, and the configuration hash, and the fake's image keys, which are now canonical. The tests for Parts A to D2a are unchanged.
- **Residuals:**
  - Part E must install the two npm configuration files;
  - a Compose backup made by `4f89326`, before the hash existed, needs a fresh backup. None exists outside tests.
- **VM stage** gains real root npm configuration loading and lifecycle scripts, and real Compose refusal of `include:` and `extends` across parser versions.

### Verification

The writing session ran fmt, both clippy runs, the release build with its 51-pattern hook scan and the privacy scan; all were clean. Opus 5.5 reran `cargo test --locked --workspace --no-fail-fast` on the build host on the final sources: 1751 passed, 0 failed, 13 ignored (the existing environment-gated tests). All 213 root-ns tests ran through `bwrap` and passed, none skipped. The `crt-static` release `ud-root` contains no test-hook string; only the two control strings match. A search of the changed files found no private host names, addresses, account names, thread ids or local paths.
