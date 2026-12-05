# GPT-6 Astra review P235: Task 28 Part B2d, owner decision 50 and fixes for review P234

- **Review:** GPT-6 Astra, round P235 (2026-11-09), in its own worktree,
  of `git diff 32decf7..ce401fa`:
  - `6c9856e`, owner decision 50 (DESIGN 13 row 50, amending 49), reviewed
    for whether the code implements it;
  - `ce401fa`, made by Opus 5.5 through a helper session: the owner's
    per-host setting *user files are on network storage*, the removal of
    mount-based classification and `path-mounts`, and P234-C4.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings and non-blocking
  notes. P235-C1 and C2 are medium. No private operational material was
  found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`ce401fa`.

---

## Part 1 — Review text (P235)

> **CHANGES REQUIRED**
>
> Reviewed `32decf7..ce401fa`; references below are into `ce401fa`. P234-C1–C3 are closed by deletion. C4 is fixed for newly recorded labels, but misses existing interrupted runs.
>
> 1. **P235-C1 — Medium: fallback ignores an abnormal wrapper exit.**
>
>    update-desk/crates/ud-exec/src/run.rs:1608 checks only `state == "ended"` and the refusal code before accepting fallback. `ended` does not establish that the step exited normally.
>
>    A concrete benign-failure route: `path-read` refuses a network filesystem, writes and renames its outcome, then directory synchronization fails (update-desk/crates/ud-root/src/state.rs:452). The step exits **9**, rather than the ordinary refusal exit **1**. If subsequent result recording succeeds, the wrapper reports `ended` with that failed result (update-desk/crates/ud-root/src/lib.rs:754). A ticked host nevertheless accepts the backup or restore through fallback.
>
>    Check the sealed process result as well as the outcome, distinguishing the normal refusal exit from a wrapper failure. This concerns the promised failed-unit behavior, not the owner-accepted ability to force a read refusal.
>
> 2. **P235-C2 — Medium: upgrading with an interrupted run still loses its evidence label.**
>
>    update-desk/crates/ud-store/src/run_record.rs:83 searches exclusively for `$.evidence_label`. Runs written by `32decf7` instead persist `root_read.unconfirmed`, containing each path and its reason. update-desk/crates/ud-store/src/migrations/0041_user_files_on_network.sql:15 supplies no conversion.
>
>    Leave such a run running, stop the old desk, and start `ce401fa` against its database. Recovery calls `interrupt_in` (update-desk/crates/ud-store/src/run_record.rs:855), but the lookup finds nothing and stores only the generic interruption reason. Adoption has the same gap.
>
>    Recover the label from the legacy classification when the new key is absent, or migrate that evidence before recovery.
>
> **Non-blocking notes**
>
> - One stale DESIGN sentence remains: update-desk/docs/DESIGN.md:13122 still says `reach` uses `fuse_fs`. The classification function is gone.
> - The setting uses owner-session, CSRF and recent-auth checks. I found no separate API or Pi-tool setter. Snapshot creation reads and writes the value within one immediate transaction; subsequent reads use the frozen value. Missing rows default off, and migration application is transactional and idempotent.
> - For current-format evidence, restart, adoption and command uncertainty find the top-level label and avoid duplicating it. I found no new fallback route for an unticked host whose snapshot records a working wrapper.
> - Verb removal, signer scope and release-hook scan lists are consistent. Actual release artifacts and kernel automount behavior remain unverified here.
> - Control-channel withholding, delay and replay remain the accepted Task 28b residuals. No private operational material was found in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P235-C1 fallback ignores an abnormal wrapper exit | On a ticked host, a refusal falls back only when systemd recorded the normal refusal exit (`exit-code`, `exited`, status 1), checked by `run::unit_exited`. **Designer's call:** a matching record also confirms only on the normal finish (`success`, `exited`, status 0). An outcome written before a later failure is not the step's last word, and the desk cannot tell what failed after it. Such a match was already refused by `verb_ok`; the explicit check makes the rule visible. **Sweep:** `confirm_as_root` is the only reader of `path-read`'s outcome, for backup and restore. `deb-installed` and `compose-status` go through `verb_ok`, which refuses a unit that did not succeed, and have no fallback. | `ud-exec/src/run.rs` |
| P235-C2 upgrading with an interrupted run still loses its evidence label | A lookup, not a migration, so no data is rewritten. When `evidence_label` is absent, the store reads the legacy non-empty `root_read.unconfirmed` from the backup step and rebuilds the label as that older desk wrote it: the label text and each path's reason. This covers restart recovery, adoption and command uncertainty. The label text now lives once, as `ud_store::ACCOUNT_EVIDENCE_LABEL`, and `run::ACCOUNT_EVIDENCE_LABEL` refers to it. | `ud-store/src/run_record.rs` |

### Tests

- **C1:** on a ticked host, exit 9 after a refusal, and exit 9 after a matching record, both end *not started: backup failed*, unlabelled. The fake host's refused step now exits 1, as the real wrapper's does, and a test can force an abnormal exit after the outcome is written.
- **C2:** a legacy `unconfirmed` list keeps its label at both recovery and adoption, an empty list gives no label, and the legacy step is left unchanged.

### Notes

- **The stale DESIGN sentence:** the last current-tense mention of `reach` is corrected. The first slice's *As built* wire list and PLAN's P233 C1 entry are marked superseded where they named `path-mounts`, `reach` or `user_mountable`. A grep finds no other such text reading as current.
- DESIGN 14.5 has *As built (PLAN Task 28 review P235)*, and PLAN Task 28 a *Review P235* entry.
- The wrapper is unchanged (`ud-root`, `ud-root-proto` and `ud-xfer` are untouched), so this round adds no install-command rerun.
- Astra's other non-blocking notes needed no change. The control-channel residuals stay with PLAN Task 28b.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2309 passed, 0 failed, 19 ignored; all 326 root-ns tests passed;
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass.
