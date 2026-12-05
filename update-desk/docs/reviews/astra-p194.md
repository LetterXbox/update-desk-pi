# GPT-6 Astra review P194: Task 27 Part E, the per-host install bundle

- **Review:** GPT-6 Astra, round P194 (2026-11-07), in its own worktree,
  of `git diff 970d55a..9982b42`: PLAN M8 Task 27 Part E, made by Opus 5.5
  through a helper session. The desk offers the release `ud-root`; each
  host gets an install page with the sudoers line, the fixed files and a
  downloadable install script holding its request key; the desk never
  runs it; the capability probe recognises the installed wrapper. Code
  read only; the reviewer did not compile or run the tests, or the
  script.
- **Verdict:** **changes required**, with three findings (P194-C1 to C3)
  and non-blocking notes. No injection route through the script's
  substituted values was found. No private operational material was
  found.
- **Responses:** Opus 5.5 made the fixes, through a helper session, in
  the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers
refer to `9982b42`.

---

## Part 1 — Review text (P194)

> **CHANGES REQUIRED**
>
> 1. **P194-C1 — High: an unsupported wrapper becomes trusted for root actions.**\
>    References: update-desk/crates/ud-adapters/src/capability.rs:477; update-desk/crates/ud-adapters/src/root.rs:705; update-desk/crates/ud-core/src/checker.rs:2275; update-desk/docs/DESIGN.md:9540.
>
>    Recognition accepts any syntactically valid version and SHA-256. The downstream wrapper gates check only that a wrapper is recorded. An older release that understands the same protocol but lacks subsequent safety fixes can therefore answer the probe and become eligible for actions. The install page’s mismatch warning does not prevent this.
>
>    **Suggested fix:** separate observing an installed identity from trusting it. Require a supported release identity or explicit compatibility policy before recording an actionable wrapper. Persist the trusted identity independently of the downloadable artifact so restarting without that file remains supported. Test rejection of an unsupported older wrapper and continued recognition of a trusted wrapper when the release file is unavailable.
>
> 2. **P194-C2 — Medium: bundles use stale enrolment accounts after host settings change.**\
>    References: update-desk/crates/ud-web/src/routes/install.rs:44; update-desk/crates/ud-web/src/routes/install.rs:63; update-desk/crates/ud-web/src/routes/install.rs:81; update-desk/crates/ud-store/src/auth.rs:397; update-desk/crates/ud-adapters/src/checker.rs:2550.
>
>    `parts()` accepts the latest stored enrolment without comparing its settings hash with the current host. Changing the SSH user or destination clears host-key/identity state but retains enrolment history. The install page can consequently generate a sudoers rule for the previous dedicated account, enable lingering for obsolete accounts, and display the previous machine’s wrapper status. Running that bundle leaves the newly configured login unable to use the wrapper and grants the rule to the wrong account.
>
>    **Suggested fix:** require the enrolment’s `settings_sha256` to match the current host, using the existing checker convention. Refuse stale bundles before generating a key and direct the owner to enrol/re-check. Cover dedicated-account, destination and per-user-account changes.
>
> 3. **P194-C3 — Medium: GET and HEAD can create a persistent request key without CSRF protection.**\
>    References: update-desk/crates/ud-web/src/routes/install.rs:205; update-desk/crates/ud-web/src/routes/install.rs:260; update-desk/crates/ud-web/src/request_keys.rs:128; update-desk/crates/ud-web/src/csrf.rs:45; update-desk/docs/DESIGN.md:4666.
>
>    Both GET handlers call `ensure_request_key`, which writes a secret-store slot and database record. GET—and Axum’s corresponding HEAD handling—bypasses the CSRF guard. A cross-site top-level navigation in no-password mode can therefore create the credential without a token or matching Origin. This does **not** establish cross-origin disclosure of the key, but it violates the existing mutation-protection contract.
>
>    **Suggested fix:** create the bundle/key through an authenticated, CSRF-protected POST, retaining recent authentication in password mode. Make GET/HEAD retrieval-only. Test that retrieval and cross-site requests cannot create a key.
>
> Non-blocking notes:
>
> - **Installer:** I found no substitution-based injection. Host/account grammars exclude quotes, newlines, shell metacharacters and replacement markers; paths and Docker bytes are fixed. Existing symlinks, foreign-owned targets and directory-valued wrapper destinations are rejected. Root-owned, non-writable ancestors prevent a non-root attacker from replacing destinations between checks and writes. Concurrent root modification remains outside that protection.
> - **Sudoers and failure handling:** the argument-free rule, active filename `update-desk`, ignored staging filename, 0440 mode and two validation stages are appropriate. However, the failure test at update-desk/crates/ud-root/tests/root_ns.rs:15417 exercises only `visudo -cf`. Add coverage for successful individual validation followed by failed global validation, including an existing drop-in. The implemented rollback deletes that prior rule rather than restoring it.
> - **Key handling:** creation is serialized and reuses the recorded slot; the probe never creates a key. I found no new disclosure through ordinary APIs, Pi, logging or filenames. Session checks, password re-authentication and global `no-store` headers cover the secret-bearing responses.
> - **Release loading:** the marker scan and SHA-256 comparison implement the stated checks. ELF magic and marker absence are format/build guards, not proof of a compatible wrapper; C1 addresses that distinction.
> - **Checklist and regressions:** the 20 items account for the earlier Part E obligations, with per-host executable paths explicitly replaced by a fixed-build limitation and real installation validation deferred to Task 32. The PLAN completion box should remain open pending these findings. I found no other direct regression to the accepted wrapper implementations or new private operational material in the diff. Test results were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings, and the note on the sudoers rollback, are accepted
and fixed. DESIGN 14.4 *As built (Part E)* has a new *The trusted
release* section and rewritten items 5, 6, 14, 17 and 20. DESIGN 9.3 now
states that GET and HEAD create nothing. PLAN Task 27 has a *Review
P194* entry, and the Part E box is unticked until review.

| Finding | Response | Where |
|---|---|---|
| P194-C1 an unsupported wrapper becomes trusted for root actions | **Trusted release** (designer's call, the coordinator's). The store keeps one trusted release, its version and SHA-256 (migration 0035). It is set from the release wrapper loaded at start, and kept when a later start has no file or a refused one. A new release with a different hash replaces it; the replacement is logged and named on every install page. The probe still records the observed identity. The host's wrapper is *actionable* only when its hash equals the trusted release; otherwise root-needing items are monitor only, with the reason "the installed wrapper is not the desk's current release; run the install command again". Checker step 7, the Update row decision and the signer all ask whether the wrapper is actionable, and the signer requires the snapshot to name exactly the trusted wrapper. When the trusted release changes, the store appends, in the same transaction, a revision with trust off for each affected host. Earlier revisions are never changed. | `ud-store/src/enrolments.rs`, `ud-core/src/enrolment.rs`, `ud-adapters/src/capability.rs`, `ud-adapters/src/root.rs`, `ud-core/src/checker.rs`, `ud-core/src/update_row.rs`, `ud-web/src/lib.rs`, tests |
| P194-C2 bundles use stale enrolment accounts after host settings change | The page requires the enrolment record's `settings_sha256` to match the current host, by the checker's convention. Otherwise it asks the owner to re-check or enrol again, makes no key and offers neither download. | `ud-web/src/routes/install.rs`, tests |
| P194-C3 GET and HEAD can create a persistent request key without CSRF | The key and bundle are made only by `POST /hosts/{id}/install`, the page's **Create install bundle** form. The POST passes the CSRF and Origin guard and needs recent authentication in password mode. GET and HEAD only retrieve, and the script download needs an existing key. | `ud-web/src/routes/install.rs`, `ud-web/src/request_keys.rs`, tests |
| Note: the sudoers rollback deletes a previous rule | An existing drop-in is kept under a name sudo ignores. If the global `visudo -c` check fails, it is restored; only when there was none before is the new rule removed. | `ud-root-proto/src/bundle.rs`, tests |
| Note: the PLAN box should stay open | Unticked. | `docs/PLAN.md` |
| Other notes (no injection; key handling; release loading; checklist) | No change. | — |

### Notes

- **Designer's calls (the helper's):**
  - The trusted release's version is the desk's own build version, since a wrapper's version cannot be read without running it; only the hash decides.
  - The trust flag is part of the revision content but is left out when false, so hosts without a trusted wrapper keep their revisions on upgrade.
  - Records stored before this change read as untrusted until the host is re-checked.
  - The wrapper download is also refused for a stale record.
  - The checker version moves to `checker-9`.
- **Residual:** if a stored enrolment record is corrupt, the desk's start now fails when the trusted release changes, because every host's latest revision is read then.
- **Tests added:**
  - an untrusted or older wrapper is not actionable, in the probe, checker, row and signer;
  - a trusted release outlives its file across a restart, without moving revisions, and a new release withdraws trust at once;
  - only a same-origin POST with the token makes a key, while GET, HEAD and cross-site, no-origin or wrong-token POSTs make none;
  - dedicated-account, destination and per-user-account changes give no bundle;
  - root-ns cases for replacing an earlier sudoers rule and restoring it when the global check fails, with and without an earlier rule.

### Verification

The helper ran fmt, both clippy runs, the release build (byte-identical to the previous one) with its hook scan (only `DPKG_FRONTEND_LOCKED` and `DPkg::NoTriggers=true` matched) and the privacy scan; all were clean. Opus 5.5 reran on the build host:
- fmt clean;
- `cargo test --locked --workspace --no-fail-fast`: 1928 passed, 0 failed, 13 ignored (the existing environment-gated tests);
- all 310 root-ns tests ran through `bwrap` and passed, none skipped.

A search of the changed and new files found no private host names, addresses, account names, thread ids or local paths.
