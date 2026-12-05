# GPT-6 Astra review P250: Task 28c Part A, fixes for review P248

- **Review:** GPT-6 Astra, round P250 (2026-11-11), in its own worktree,
  of `git diff 038a4f7..a60863a`: the answer to P248 (owner decision 53),
  made by Opus 5.5 through a helper session. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with four findings and non-blocking
  notes. P250-C1 is high, and C2 to C4 are medium. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. The coordinator made the scope call for C4.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `a60863a`.

---

## Part 1 — Review text (P250)

> **CHANGES REQUIRED**
>
> References are into `a60863a`, relative to `update-desk/`. Four blocking findings:
>
> 1. **P250-C1 — High: scheduled-check pruning reverses historical masking.**
>
>    An assistant card’s scheduled `checker-10` run records a parseable secret as its installed version. After upgrading, it is initially masked. Once five newer scheduled checks finish, `finish_card_check` deletes the originating checker row but retains its observation. `installed_shown` then finds no originating run and returns `true`.
>
>    The old value becomes visible through `ud_evidence_get`. A historical click snapshot referencing that observation also exposes its installed value again, along with the run detail and verification failures this change now masks using the same predicate. This requires only ordinary scheduled re-checks.
>
>    Preserve disclosure provenance independently of prunable checker rows, and handle already-orphaned checker observations conservatively.
>
>    References: `crates/ud-store/src/card_checks.rs:473`, `:491`, `:501`; `crates/ud-assistant/src/tools.rs:647`; `crates/ud-web/src/view_updates.rs:570`.
>
> 2. **P250-C2 — Medium: several readers use a card-selected subdirectory as the filesystem boundary.**
>
>    Enrol `/srv/demo`, with a pre-existing filesystem mounted at `/srv/demo/venv`. An assistant pip card may name that venv because admission requires only lexical containment beneath an enrolled root. Its requests use `/srv/demo/venv` as `Request.root`. `Root::open` crosses mounts while opening that root, then records the mounted filesystem’s device. The subsequent `dist-info` search and `METADATA` read therefore succeed.
>
>    Exploration anchors the same path at the enrolled `/srv/demo` and refuses the mount crossing. Runtime, release and Homebrew readers likewise accept nested reader roots. The `file_version` requirement that its root equal an enrolled root does not protect these readers.
>
>    Anchor each operation at the applicable enrolled root, preserving exploration’s longest-root selection, rather than treating the reader’s working directory as authorization.
>
>    References: `crates/ud-core/src/checker.rs:1435`, `:1553`; `crates/ud-adapters/src/checker.rs:988`, `:1050`; `crates/ud-adapters/src/readers.rs:147`; `crates/ud-read/src/ops.rs:208`; `crates/ud-adapters/src/explore.rs:119`.
>
> 3. **P250-C3 — Medium: final-component bind mounts bypass the Linux boundary.**
>
>    With `/srv/demo` enrolled, consider a pre-existing bind mount of a regular file onto `/srv/demo/tool/VERSION`, with source and destination on the same device. An assistant `file_version` card reaches the ordinary `tool` parent, then opens `VERSION` using plain `openat`. The subsequent `st_dev` comparison passes, and the file’s first line is returned.
>
>    Exploration applies `RESOLVE_NO_XDEV` to the complete relative path and rejects that bind mount. No mount operation by Pi is necessary. Final-directory enumeration and final-component `stat` likewise rely on device equality, which cannot distinguish same-device bind mounts.
>
>    Enforce the mount boundary on the final component as well as the parent walk.
>
>    References: `crates/ud-read/src/ops.rs:262`, `:298`, `:357`, `:403`; `crates/ud-adapters/src/explore.rs:222`.
>
> 4. **P250-C4 — Medium: forged listing completeness still defeats the 500-entry bound.**
>
>    Reuse P248’s cask example: `.metadata` enumerates 500 harmless hidden files before its valid version directory. The helper’s larger listing includes that directory. Under the stated forgeable-output threat model, a wrapper can retain the version entry, omit the hidden entries, and report `partial=[]`, `capped=false`. The new check accepts this short “complete” listing; subsequent genuine timestamp and receipt reads produce the installed version.
>
>    Exploration’s actual bounded listing of the same directory returns the first 500 entries and excludes that version name. Thus Pi gains a real name beyond the permitted baseline; this is more than merely supplying an invented version. Runtime and release membership checks trust the same forgeable completeness assertion.
>
>    The bound needs trustworthy enforcement; counting an unauthenticated response does not establish the parent’s actual size or completeness.
>
>    References: `crates/ud-adapters/src/brew.rs:815`, `:824`; `crates/ud-adapters/src/app_state.rs:184`, `:199`; `crates/ud-adapters/src/helper.rs:434`; `crates/ud-adapters/src/explore.rs:316`.
>
> Non-blocking notes:
>
> - C1’s answer-variant checks close the reported extraction bypass.
> - I found no concrete content-disclosure route through the host-fact exception: launch-input text is dropped, and membership exposes fixed classifications rather than that text.
> - Staging computes and records the build hash; use verifies it, and protocol-1 responses fail without fallback. However, `pip_metadata` collapses `HelperError::Outdated` into `venv_unreadable`, losing the promised re-staging diagnostic (`crates/ud-adapters/src/checker.rs:988`).
> - I found no private operational material in the reviewed diff. W-M3 was excluded.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response |
|---|---|
| P250-C1 pruning reverses the masking | Each observation carries the card's author kind and the run's checker version, in an append-only `observation_provenance` table (migration `0042`). `finish_card_check` writes it in the same transaction that records the observation, and existing rows were backfilled. A checker observation with no provenance is masked, and so is a check that can no longer be found. |
| P250-C2 a card-chosen root becomes the boundary | Every read under an assistant card's policy is rooted at the longest enrolled root that holds the reader's directory, as exploration selects it. The reader's own directory is first checked as a path beneath that root. A read beneath no enrolled root is refused. |
| P250-C3 a bind mount on the final component | On Linux, for a read kept to the root's file system, the final open, stat and listing all use `openat2` with `RESOLVE_BENEATH \| RESOLVE_NO_SYMLINKS \| RESOLVE_NO_XDEV`, the same flags exploration uses. Without `openat2`, such a read is refused. |
| P250-C4 forged listing completeness | **Scoped, not defended** (the coordinator's call). A forged helper answer requires a login-shell interceptor in the item's account. During a clicked update Pi already acts as that account through `ud_host_run`, whose screen does not restrict reading the account's files. So a forged answer can carry only what Pi can already read as that account. The disclosure rules bind honest reads under Pi's choice of card. This is recorded in DESIGN 14.2 and under 14.5's *Known limit: the account's own evidence*. The 500-entry bound stays for honest listings. |

### Notes

- `pip_metadata` keeps the helper's own failure class (for example *stage
  it again*).
- `CHECKER_VERSION` stays `checker-13`, because a stored input evaluates
  as before.
- **Operator action:** the read helper's build and hash change again, so
  it must be staged again on every remote host. Until then each use fails
  its hash check, with no fallback.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2424 passed,
    0 failed, 19 ignored;
  - workspace clippy and fmt pass.
