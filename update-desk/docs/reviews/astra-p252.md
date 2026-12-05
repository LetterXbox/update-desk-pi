# GPT-6 Astra review P252: Task 28c Part A, fixes for review P250

- **Review:** GPT-6 Astra, round P252 (2026-11-11), in its own worktree,
  of `git diff 51826b4..e7118a3`: the answer to P250 (owner decision 53),
  made by Opus 5.5 through a helper session. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with three findings and non-blocking
  notes. P252-C1 is high, and C2 and C3 are medium. The reviewer found no
  further concrete honest-read disclosure route beyond these. No private
  operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `e7118a3`.

---

## Part 1 — Review text (P252)

> **CHANGES REQUIRED**
>
> References are relative to `update-desk/` at `e7118a3`. Three findings:
>
> 1. **P252-C1 — High: pre-fix `checker-13` observations remain unmasked.**
>
>    Before this change, an assistant card can honestly read a parseable value through P250’s final-component bind mount and record it under `checker-13`. Migration 0042 preserves that checker version. Because `PROVENANCE_SINCE` remains 13, `installed_shown` returns true after upgrading, and `ud_evidence_get` still returns the value. Re-staging the helper cannot repair historical disclosure.
>
>    The unchanged evaluation of stored input does not establish that its acquisition respected the corrected boundary. Advance the acquisition/disclosure revision—or the existing checker version and provenance threshold—and mask pre-fix assistant observations.
>
>    References: `crates/ud-store/src/migrations/0042_observation_provenance.sql:20`; `crates/ud-store/src/card_checks.rs:505`; `crates/ud-core/src/checker.rs:144`; `crates/ud-assistant/src/tools.rs:647`; `docs/DESIGN.md:6472`.
>
> 2. **P252-C2 — Medium: an unre-staged helper continues performing the forbidden honest read.**
>
>    Upgrade the desk while leaving the previous protocol-2 helper staged on a remote Linux host. `StagedHelper::from_row` retains its old hash; verification compares the remote executable against that same stored hash, so it succeeds. Protocol 2 also remains accepted.
>
>    An assistant `file_version` read of `/srv/demo/tool/VERSION`, with a pre-existing same-device file bind mount on `VERSION`, therefore still uses the old final `openat` and returns the mounted content. No forged response is involved. The documentation’s promised hash failure does not occur.
>
>    Require the corrected helper before dispatch, through a protocol/capability revision or comparison against the current approved build.
>
>    References: `crates/ud-adapters/src/helper.rs:156`, `:373`, `:411`, `:436`; `crates/ud-read/src/lib.rs:26`; `docs/DESIGN.md:6529`.
>
> 3. **P252-C3 — Medium: the new stat branch breaks the supported macOS helper build.**
>
>    `Root::run` now references `OFlag::O_PATH` without a target guard. That flag is unavailable on macOS. The branch’s runtime condition does not prevent Rust from type-checking it, so both macOS helper targets fail to build.
>
>    Keep the `O_PATH` implementation Linux-specific and retain an appropriate non-Linux stat/device check. The new Linux mount-namespace test also needs a platform guard; otherwise macOS test runs require an unrelated namespace-skip setting.
>
>    References: `crates/ud-read/src/ops.rs:330`, `:334`; `crates/ud-adapters/src/helper.rs:35`; `crates/ud-read/tests/helper.rs:310`.
>
> **Non-blocking notes**
>
> - Migration 0042’s backfill is transactional: migrations run inside an exclusive transaction. New observations, provenance and pruning share an immediate transaction. Provenance references observations rather than prunable checks. I found no pruning race; missing provenance and missing checks are masked conservatively.
> - C2 selects the longest enrolled root containing the reader directory, including equality and overlapping roots. The corrected Linux final opens and listing descents carry all three required resolve flags.
> - **Further concrete honest-read routes remain:** the stale-helper route and historical disclosure above. Beyond those, I found no additional concrete disclosure route in the reviewed paths. A useful standing rule would be: “Every tightening of assistant-reader access or disclosure must invalidate incompatible helper implementations and historical evidence. Retained evidence may be shown only when its acquisition revision establishes the current no-consent boundary; unknown provenance is masked.”
> - I applied the forged-output scope exclusion, excluded W-M3, and found no private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response |
|---|---|
| P252-C1 pre-fix `checker-13` observations unmasked | `CHECKER_VERSION` is `checker-14`, and `PROVENANCE_SINCE` is 14. Assistant observations recorded under `checker-13` or earlier are masked everywhere, and the stored evidence is kept. The checker version serves as the acquisition revision, rather than a separate constant. The review's standing rule is in DESIGN 14.2. |
| P252-C2 an old helper keeps working | The read helper's protocol is 3, and the desk sends it with every request. An older helper refuses the request before opening the root, and the desk reads that as `helper_outdated`. |
| P252-C3 the macOS helper build breaks | The `O_PATH` stat branch and the Linux-only tests are behind `target_os = "linux"`. Elsewhere, a stat compares the entry's device with the root's, as exploration does. The build host has no macOS targets, so this was checked by reading the code, not by compiling it. |

### Notes

- **Operator action:** stage the read helper again on every remote host
  (protocol 3).
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2431 passed,
    0 failed, 19 ignored;
  - workspace clippy and fmt pass.
