# GPT-6 Astra review P225: Task 28 Part B2c, first slice

- **Review:** GPT-6 Astra, round P225 (2026-11-08), in its own worktree,
  of `git diff 42176fe..e8a5fba`: Part B2c's first slice, made by Opus 5.5
  through a helper session. It adds the container kind (backup through
  `compose-status`, `backup path` and `backup compose`; restore with a
  confirmation against the kept images), two read-only `compose-status`
  fields in the root wrapper, the *compose* check of DESIGN 14.13, the
  backed-up configuration hash in Pi's brief, and focused tests of the
  account helper's exec probe. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with one finding (P225-C1, high)
  and non-blocking notes. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes, and links into
the reviewer's worktree are written as repository paths. Line numbers
refer to `e8a5fba`.

---

## Part 1 — Review text (P225)

> **CHANGES REQUIRED**
>
> 1. **P225-C1 — High: a container can be reported updated without reaching the target image.**\
>    In update-desk/crates/ud-exec/src/verify.rs:324, `ComposeImages::Installed` accepts whichever image the service’s reference currently names. Nothing binds that image to the target digest. The separate version check in update-desk/crates/ud-exec/src/run.rs:1797 does not establish that binding: when compose facts exist, update-desk/crates/ud-core/src/checker.rs:1851 checks service repositories and returns without linking the installed reader to those images.
>
>    **Concrete route:** an accepted container card uses `file_version` under an enrolled root, in a file writable by the dedicated account. It initially contains the old digest; the registry supplies a newer target. During the clicked run, Pi writes the target digest into that file through `ud_host_run`, leaving Docker unchanged. The version check passes, and every compose sample shows healthy, stable old containers matching their unchanged local reference. The run concludes **updated**, although no container runs the target image. This requires no race or privileged Docker access.
>
>    Require trusted Docker evidence linking the target repository digest to each selected service’s image ID, then compare its containers against that ID. Add a regression using a valid digest card whose reader reports the target while Docker remains unchanged. The new fixture currently substitutes `"1.3.0"` for digest evidence (update-desk/crates/ud-exec/tests/run_host/compose.rs:278).
>
> Non-blocking notes:
>
> - The new root reads validate references before inspection, use separate argv entries, and retain bounded output and parsing. Env paths derive from checked configuration; I found no new write or execution route.
> - A fresh baseline after each fix is acceptable: DESIGN 14.5 explicitly repeats step 4. A failed window remains failed, while a later stable window can demonstrate recovery.
> - Backup adoption/reconciliation and restore ordering match the design. Failed restore confirmation quarantines before discard.
> - The focused probe tests and subprocess-based ETXTBSY fix address P224’s note by inspection. I found no private operational material in the diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P225-C1 a container can be reported updated without reaching the target image | A container item is now *updated* only when Docker, read as root, records the click's target digest for the image the service's reference names, and every container runs that image's id. The root wrapper's `compose-status` reports each service image's repository digests (`RepoDigests`, from the same `docker image inspect`), each checked as `<repository>@sha256:<hex>` with no tag, sorted, each once, at most 64; anything else refuses the status. The target is the click snapshot's `target_version`, frozen from the desk's own registry read under the card's `container_registry` repository, which neither Pi nor the host can write. A container card that is not `container_registry` under `docker_digest` fails the check. The restore confirmation also requires each reference to be back on the kept image. Multi-arch: the registry read asks for an index or manifest list first, so the target is the index digest Docker records when it pulls the tag; any other record fails the check and the item is restored. The reader's version alone no longer counts. | `ud-root/src/docker.rs`, `ud-root-proto/src/reply.rs` (`repo_digests`, `repo_digest_ok`, `MAX_REPO_DIGESTS`), `ud-exec/src/run.rs`, `ud-exec/src/verify.rs`, DESIGN 14.5 *As built (PLAN Task 28 Part B2c)* |

### Tests

- `a_target_digest_from_the_reader_alone_does_not_update_a_container` (`ud-exec/tests/run_compose.rs`): Pi writes the target digest into an account-writable version file and leaves Docker unchanged. The version check passes, but Docker's record fails the check. With the file in the backup the item ends *failed, restored*; without it, *failed, not restored*, quarantined; never *updated*.
- The container fixture now clicks a real `container_registry`/`docker_digest` card from one registry digest to another, with digests of real shape, distinct from the image ids.
- Unit tests refuse another digest, another repository's record, no record, a reference of another repository, and a reference not back on the kept image. The wire shape test refuses bad repository digests. The root-ns status test reads the digests sorted and deduplicated and refuses a tag where a digest belongs.

### Notes

- Astra's notes (the fresh baseline per fix attempt, the new root reads, backup adoption and restore order, the probe tests and the ETXTBSY fix) needed no change.
- Only the VM stage can show that Docker records the index digest under both the classic and the containerd image store, and that the checks pass on a real Docker host.
- Verification, rerun by the coordinator on the build host: `cargo test --locked --workspace --no-fail-fast`: 2241 passed, 0 failed, 19 ignored; all 311 root-ns tests passed. fmt, workspace clippy (all targets) and `ud-root` clippy pass; the release builds and both marker scans pass for `ud-root` and `ud-xfer`.
