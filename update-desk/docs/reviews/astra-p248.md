# GPT-6 Astra review P248: Task 28c Part A, fixes for review P246

- **Review:** GPT-6 Astra, round P248 (2026-11-11), in its own worktree,
  of `git diff af880db..2241056`: the answer to P246 (owner decision 53,
  the provenance rule), made by Opus 5.5 through a helper session. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with four findings and non-blocking
  notes. P248-C1 and C2 are high, and C3 and C4 are medium. The provenance
  rule is accepted as policy, and so is the Docker digest exception. No
  private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `2241056`.

---

## Part 1 — Review text (P248)

> **CHANGES REQUIRED**
>
> References below are into `2241056`, relative to `update-desk/`.
>
> 1. **P248-C1 — High: a forged helper response bypasses the shared extraction.**
>
>    `file_version` requests `Extract::Text`, but applies `file_version_value` only when the response is `Outcome::Text`. A different successful response falls through to `file_version_outcome`, which accepts the first string in `Outcome::Fields`, without checking its pointer or applying exploration’s extraction limits.
>
>    Under the stated forgeable-control-output threat model, return `Fields` containing a valid SemVer with build metadata longer than 64 bytes for a `VERSION` reader. The checker accepts and records it, whereas exploration’s `VERSION` extraction refuses that line. This is a concrete difference from the accepted baseline, independent of whether an ordinary VERSION value is sensitive. Require the requested response variant and fail closed on other successful variants.
>
>    References: `crates/ud-adapters/src/checker.rs:1312`, `:1160`; `crates/ud-adapters/src/helper.rs:430`; `crates/ud-adapters/src/explore.rs:679`.
>
> 2. **P248-C2 — High: saved “Not tracked” reasons still expose pre-checker-12 read values.**
>
>    Before upgrading, an assistant card under `checker-9` can fail three times after reading a non-metadata file whose contents do not parse as SemVer. That checker’s step-5 reason included the installed value, and the third failure saved that reason in `card_not_tracked`.
>
>    After upgrading, Monitoring still copies `n.reason` directly into its “Not tracked” section. Neither `Store::installed_shown` nor the current-checker validation used elsewhere protects this surface. A no-password GET therefore reveals the old value. The saved reason is also returned by the repeated-claim path when that discovery session remains usable. Mask historical reasons using their originating check, while retaining the stored evidence.
>
>    References: `crates/ud-store/src/card_checks.rs:247`, `:603`, `:654`; `crates/ud-web/src/view.rs:1709`; `crates/ud-web/templates/monitoring.html:84`; `crates/ud-assistant/src/tools.rs:1801`.
>
> 3. **P248-C3 — Medium: the cross-mount residual violates the access baseline.**
>
>    Enrol `/srv/demo`, with a pre-existing filesystem or bind mount at `/srv/demo/tool/data`. An otherwise valid assistant card can read `tool/data/VERSION` through `file_version`. The helper’s directory walk permits mount crossings, and its final file open checks regular-file type and link count but not the mount boundary. It consequently returns the value where exploration returns `OtherFilesystem`.
>
>    This also affects local Linux reads: they call `ud_read::serve` in process. No forged response or new privileged operation by Pi is necessary. Enforce exploration’s mount boundary from the enrolled root; merely documenting the difference does not satisfy the accepted rule.
>
>    References: `crates/ud-adapters/src/checker.rs:1286`; `crates/ud-adapters/src/helper.rs:389`; `crates/ud-read/src/ops.rs:307`, `:348`; `crates/ud-adapters/src/explore.rs:222`.
>
> 4. **P248-C4 — Medium: directory-entry readers do not preserve the listing bound.**
>
>    Consider a cask `.metadata` directory whose filesystem enumeration returns 500 harmless hidden files before its valid version directory. Exploration includes hidden names and stops after 500 entries, so it does not return that version directory. The cask reader admits up to 1,000 entries, skips hidden entries during selection, reads the valid timestamp and caskfile, and returns the version. With one timestamp, the joined listing contains only 502 entries and remains complete.
>
>    Runtime and release readers likewise establish existence through a direct stat/read without establishing that the parent’s bounded listing would return the selected name. Existing, allowed names alone do not establish equivalence under the required bounds.
>
>    References: `crates/ud-adapters/src/explore.rs:316`; `crates/ud-adapters/src/brew.rs:264`, `:309`, `:815`, `:842`; `crates/ud-adapters/src/app_state.rs:125`, `:214`.
>
> Non-blocking notes:
>
> - On the expected `Text` response path, shared extraction preserves trimming, the first-non-empty-line rule, field redaction and field limits. `pip_metadata` now uses exploration’s exact `METADATA` extraction; its case-sensitive, last-matching `Version` behavior differs from the older `metadata_version` parser, but not from the accepted baseline.
> - The nonrecursive cask traversal closes P246-C3. The root pip derivation is withheld and labelled. For paths the current readers construct, I found no concrete C6 exemption beyond the designated package components; owner patterns still apply.
> - The Docker digest exception is reasonable as an explicit, narrow disclosure exception. Digest syntax does not authenticate forgeable account output; sealed verification of the selected services remains necessary for completion.
> - `opaque` remains a documented compatibility restriction. I found no private operational material in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response |
|---|---|
| P248-C1 a forged helper response bypasses the shared extraction | A reader accepts only the answer type it asked for. `file_version` takes `Fields` only when it holds exactly the requested pointer, and `Text` only for a first-line or regex read; a provenance reader takes only `Text`. Any other successful answer is a failed read (`unexpected_answer`). The other readers already refused variants they did not ask for. |
| P248-C2 saved *Not tracked* reasons show old values | One rule covers every stored text derived from an assistant card's read. It applies by the originating check's author and checker version, so such text reads *recorded under an earlier checker; check the card again*. That covers observations, Monitoring's checker answer, *Not tracked* reasons on Monitoring and in the repeated-claim refusal Pi gets, and a batch item's run detail and verification-failure texts. Stored rows are kept. |
| P248-C3 the cross-mount residual | A read request can ask to stay on the root's file system. The desk asks this for every assistant card's installed read. The read helper then neither opens, stats nor descends into another file system beneath the root, and returns `OtherFilesystem`. The checker's own host-fact reads beneath `/` are unchanged. |
| P248-C4 the listing bound | A directory-entry reader returns a name only from a parent listed whole with at most 500 entries, hidden ones included. That covers the runtime reader's `versions_root`, the release reader's `releases/` and a cask's `.metadata`. A formula's rack was already capped at 20. |

### Notes

- **Operator action after deploying:** stage the read helper again for every
  remote host (Monitoring → Hosts → *Stage read helper*). Its protocol and
  hash change. A helper staged before this answers *helper_outdated*, and
  nothing falls back to another read. A local Linux host reads in the
  desk's own process and needs nothing.
- `CHECKER_VERSION` is `checker-13`. Assistant values recorded under
  `checker-12` are masked like older ones, because a `checker-12` answer
  may rest on a read the readers now refuse.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2414 passed,
    0 failed, 19 ignored;
  - workspace clippy and fmt pass.
