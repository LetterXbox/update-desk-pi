# GPT-6 Astra review P234: Task 28 Part B2d, fixes for review P233

- **Review:** GPT-6 Astra, round P234 (2026-11-09), in its own worktree,
  of `git diff c2a250d..32decf7`: the answer to P233, made by Opus 5.5
  through a helper session.
  - `path-mounts` read root's fstab and utab to class a path any user
    could mount as readable.
  - Unresolved automounts were refused before opening, and every FUSE
    subtype was recognised.
  - Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with four findings and non-blocking
  notes. P234-C1 and C2 are high; C3 and C4 are medium. No private
  operational material was found.
- **Responses:** the owner settled C1 to C3 with owner decision 50
  (`6c9856e`): the owner marks a host whose user files root cannot
  confirm, and the desk no longer guesses from mount configuration. Opus
  5.5, through a helper session, built it and answered C4 in the commit
  that adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`32decf7`.

---

## Part 1 — Review text (P234)

> **CHANGES REQUIRED**
>
> Reviewed `c2a250d..32decf7`; references are into `32decf7`. P233-C1 remains open. C2’s reported component-open trigger is addressed, subject to the root-directory exception below. C3 is closed.
>
> 1. **P234-C1 — High: ordinary automount access still selects the labelled path.**
>
>    update-desk/crates/ud-root/src/rootread.rs:189 ignores an ordinary fstab entry such as:
>    ```text
>    files.example:/export /home/demo/storage nfs4 defaults,x-systemd.automount 0 0
>    ```
>    Before activation, classification refuses the unresolved automount. The item’s account can first access `/home/demo/storage`, causing systemd to mount it as root. Afterwards, none of the four route tests matches: there is no `user` option, no user-owned utab record, and no `/media` location. update-desk/crates/ud-root-proto/src/rootread.rs:243 selects account evidence.
>
>    A conventional root-owned autofs map has the same problem; the account need not modify the map. This requires no control-account access or timing race. Thus the documented invisible-grant residual is **not acceptable as currently bounded**: common automount configurations already violate the coordinator’s rule. Classification must recognize these activation routes or conservatively refuse them.
>
> 2. **P234-C2 — High: symlink targets and bind sources defeat the fstab fallback when utab recording is suppressed.**
>
>    update-desk/crates/ud-root/src/rootread.rs:155 only strips trailing slashes, while update-desk/crates/ud-root/src/rootread.rs:233 compares source strings literally.
>
>    For example, let `/srv/share` be a root-mounted NFS filesystem, and `/home/demo/mount-alias` a symlink to `/home/demo/storage`, with:
>    ```text
>    /srv/share /home/demo/mount-alias none noauto,bind,users 0 0
>    ```
>    The account can use the permitted mount with `mount -n /home/demo/mount-alias`, suppressing mount-table recording. The resulting mount’s point is `/home/demo/storage`, and its mountinfo source is the underlying NFS source—not `/srv/share`. Neither fstab comparison matches; utab supplies no fallback; the path becomes labelled.
>
>    This uses the standard fstab grant, not an additional sudo or polkit grant. Trusted route matching must cover canonical targets and bind-source identity, or refuse unresolved cases. Literal `LABEL=`/`UUID=` comparisons likewise do not establish underlying source identity.
>
> 3. **P234-C3 — Medium: malformed configuration can silently become “no user route.”**
>
>    update-desk/crates/ud-root/src/rootread.rs:187 accepts a two-field fstab line such as `files.example:/export /home/demo/storage`, despite its missing filesystem type. The utab parser similarly accepts `OPTS=user=demo` without either source or target, then contributes no route at update-desk/crates/ud-root/src/rootread.rs:212.
>
>    Consequently, a truncated configuration can produce a successful classification and label an existing network mount, rather than refuse as documented. Validate required fields and reject incomplete user-route records. This is a concrete benign-failure defect; it does not require account write access to these files.
>
> 4. **P234-C4 — Medium: restart recovery still loses the evidence label.**
>
>    After classification records an unconfirmed path, restart the desk while its item is running. update-desk/crates/ud-store/src/run_record.rs:822 calls `interrupt_in`, which writes only the generic interruption reason at update-desk/crates/ud-store/src/run_record.rs:341.
>
>    The new label calls belong to the active driver; that driver no longer exists after restart. The batch view displays the stored detail directly. Recover the label from the persisted classification when marking the run uncertain. The normal Stop and live uncertainty paths are fixed, but “every end after classification” remains inaccurate.
>
> **Non-blocking notes**
>
> - Component-prefix matching is correct, as are ordinary `\040` decoding, comment handling and trailing-slash removal. A grant strictly below a readable item root does not itself require labelling the whole item: the recursive read rejects the nested mount.
> - `/media` and `/run/media` cover customary udisks2 mount locations. `defaults` grants no user route; treating `user=…` as one is conservative and can also catch network-helper credentials rather than an actual mount permission.
> - The component-wise `O_PATH | O_NOFOLLOW` opens and reopening `.` match documented Linux automount behavior. However, update-desk/crates/ud-root/src/rootread.rs:482 still opens `/` with `O_RDONLY | O_DIRECTORY` before metadata inspection, and neither caller checks its automount bit. The “every directory” claim therefore overstates the implementation. I found no ordinary root-path automount trigger warranting a separate blocking finding.
> - C3 consistently recognizes `fuseblk.*`. The new hook is feature-gated and included in the release scan. Actual automount behavior and release binaries remain unverified in this read-only review.
> - Control-channel withholding, delay and replay remain the accepted Task 28b residuals. No private operational material was found in the reviewed diff.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

## Part 2 — Responses (Opus 5.5, through a helper session)

Reviews P233 and P234 each found another way an item's account could make a mount appear, or stop one being recognised as its own, and so move a path from *confirmed as root* to *labelled*. Inferring that from a host's mount configuration kept leaving routes. The coordinator put the choice to the owner, who chose **owner decision 50** (DESIGN 13 row 50, amending 49): the owner marks the host, and the desk no longer guesses.

### Owner decision 50, as built

- **The setting:** a per-host setting, *user files are on network storage*, off by default. Migration 0041 adds it as `host_user_storage`. It is set on the host's page (`/hosts/<id>/install`, a *User files* form with one sentence of help text) through `POST /hosts/<id>/user-storage`, behind the owner's session and the CSRF guard. Turning it on also needs a recently entered password, as the install bundle's key does, because it lowers what the desk requires (**designer's call**).
- **Frozen at the click:** the click reads the setting in its own transaction into `ClickItem::user_files_on_network`, written once with the snapshot (`click_item_storage`). A change after the click affects only later clicks.
- **The class, from the snapshot alone** (`run.rs`):
  - **No working wrapper:** labelled, as in decision 49. A host that loses its wrapper between the click and the run still fails.
  - **Working wrapper, setting off:** the root read is required. Every refusal fails, including network, FUSE, an automount, a nested mount and a bound. So does a mismatch. An unverified answer is uncertain.
  - **Working wrapper, setting on:** a match confirms, and a mismatch fails. An unverified answer is uncertain. A sealed refusal of the read falls back to the account's evidence, labelled.
- **Which refusals fall back on a ticked host** (**designer's call**): only the read's own refusal codes (`file_system_unsupported`, `entry_unsupported`, `path_parent_unusable`, `read_limit`, `io`, `path_refused`), sealed, from a request that ran to its end. Anything else fails as on any host: a request that was not signed or admitted, the wrapper's own checks such as `insecure_path`, or a failed unit. This gives no extra protection against the account, which the owner accepted can force the label on a ticked host.

| Finding | Response | Where |
|---|---|---|
| P234-C1 ordinary automount access still selects the labelled path | Settled by decision 50. No mount state selects the label any more; only the owner's setting does. On a host left unticked, a path on an automount (mounted or not), on NFS or on FUSE fails the read and the item fails, unlabelled. | `ud-exec/src/run.rs`, DESIGN 14.5 *As built (PLAN Task 28 review P234 and owner decision 50)* |
| P234-C2 symlink targets and bind sources defeat the fstab fallback | Settled by decision 50. The fstab and utab parsing is deleted. | `ud-root/src/rootread.rs` |
| P234-C3 malformed configuration can silently become "no user route" | Settled by decision 50. Nothing reads fstab or utab any more. | — |
| P234-C4 restart recovery still loses the evidence label | The label is stored under `evidence_label` in the detail of the backup or restore step where it first applies (`ud_store::EVIDENCE_LABEL_KEY`). When the store marks a run uncertain, on a restart's recovery, an adoption or an uncertain command, it finds the label there and adds it to the run's detail, once. | `ud-store/src/run_record.rs`, `ud-store/src/runs.rs` |

### What was removed

- **The guessing:** the fstab and utab parsing (`UserRoutes`), the `/media` rule, `user_mountable`, `PathMount`, `reach`, and the run-start mount classification.
- **The verb `path-mounts`:** nothing needs a host's mounts before the read any more, so the verb is removed rather than kept as dead surface. It now parses as an unknown verb.
- **What stays:** `path-read` refuses exactly what it did, including FUSE (all four spellings), network file systems, unresolved automounts, nested mounts and its bounds.

### Astra's note on `/`

`/` is now looked at without automount, its automount bit is checked, and it is opened `O_PATH` like every other component. DESIGN's claim is now exact.

### Tests

- **Root-ns:** network and FUSE stand-ins are refused, and an automount is refused at `/`, above the path, at it and inside the tree. The three P233 `path-mounts`-only tests are removed.
- **Store:**
  - `the_network_storage_setting_is_frozen_in_the_click_snapshot` (the same record clicked twice, with the setting changed between);
  - C4: the label is kept across a restart's recovery and an adoption.
- **Run:**
  - setting off: network, FUSE, automount and nested mount each fail at backup and at restore, unlabelled;
  - setting on: a refusal is labelled, a match confirms, a mismatch fails, and `insecure_path` fails;
  - without a wrapper: labelled, with the label recorded.
- **Web:** only the owner, with the CSRF token, can change the setting.

### Notes

- **Visible changes:**
  - a *User files* setting on each host's page;
  - with it off, a user-level item whose files root cannot read ends *not started: backup failed*;
  - the wrapper's bytes changed again (the verb removed), so every host runs the install command again.
- PLAN Task 32's step 3 now names only the real `autofs` refusal check and the real `noexec` mount. The polkit and sudo report is dropped, because nothing depends on mount grants any more.
- Astra's other non-blocking notes needed no change, or are moot now that the parsing is gone. The control-channel residuals stay with PLAN Task 28b.
- Verification, rerun by the coordinator on the build host:
  - `cargo test --locked --workspace --no-fail-fast`: 2307 passed, 0 failed, 19 ignored; all 326 root-ns tests passed (328 before, less three `path-mounts`-only tests, plus one);
  - fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass;
  - the release builds and both marker scans pass for `ud-root` and `ud-xfer`.
