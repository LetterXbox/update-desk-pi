# GPT-6 Astra review P238: Task 28 Part B2d, second slice

- **Review:** GPT-6 Astra, round P238 (2026-11-10), in its own worktree,
  of `git diff 756dd2f..0aec21e`: Part B2d's second slice, made by Opus 5.5
  through a helper session. A user-level item's version is confirmed by a
  new root verb, `file-read`, wherever the card's reader only reads files.
  Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two findings and non-blocking
  notes. P238-C1 is high and P238-C2 is medium. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged; its links are already
repository paths. Line numbers refer to `0aec21e`.

---

## Part 1 — Review text (P238)

> **CHANGES REQUIRED**
>
> Reviewed `756dd2f..0aec21e`. References below are into `0aec21e`.
>
> 1. **P238-C1 — High: replacing the install-root directory changes the trusted owner.**
>
>    update-desk/crates/ud-root/src/rootread.rs:773 takes the current directory’s UID as authorization; update-desk/crates/ud-root/src/rootread.rs:806 then accepts any file with that UID.
>
>    Concrete route: the accepted item uses `/home/demo/app`, owned by `demo`. A previous administrative installation left a root-owned sibling directory containing a root-owned, mode-0600 `VERSION`. After backup, Pi renames `app` aside and renames that sibling to `app`. Same-parent renames require permission on `/home/demo`, not ownership of the moved directory. Neither `chown`, a link, nor a race is needed.
>
>    The wrapper now obtains UID 0 from `app` and reads its root-only `VERSION`, returning the bytes. The file can have one link and pass every existing check. The signer still sees exactly the snapshot’s paths.
>
>    Bind the read to the enrolled account’s trusted identity and reject ownership substitution. DESIGN’s assertion that only root can change the install-root owner overlooks replacing the directory at that pathname.
>
> 2. **P238-C2 — Medium: matching ownership does not establish access through parent directories.**
>
>    update-desk/crates/ud-root/src/rootread.rs:636 checks directory type, mount and identity, but not whether the item’s account can traverse it. update-desk/crates/ud-root/src/rootread.rs:868 independently walks the reader’s path as root.
>
>    Concrete benign route: an accepted card has install root `/home/demo/app` and reader `/home/demo/state/VERSION`. An administrator subsequently restricts the root-owned `state` directory to mode 0700; `VERSION` remains owned by `demo`. The account cannot traverse `state` or change its permissions. Nevertheless, the wrapper reads and returns `VERSION` because its UID matches `app`’s.
>
>    Even an honest account-read failure does not prevent this read: update-desk/crates/ud-exec/src/run.rs:2396 still invokes root verification. Failing the eventual version verdict does not undo the prohibited read.
>
>    Enforce the authorized account’s access through the path, including directory permissions and ACLs. Fixing C1’s identity binding alone does not address this case.
>
> **Non-blocking notes**
>
> - `step_dir` preserves the previous `path-read` component checks. No separate differing-version parser route was identified; extraction and package-name matching are shared.
> - Classification stays snapshot-derived. The explicitly deferred readers remain labelled; an unticked confirmed reader does not downgrade after a refusal. Ticked fallback follows the accepted main-step result rule.
> - Already-up-to-date handling, outcome wiring, hex-size limits, label persistence and release-hook registration appear consistent by inspection. The fake reverted status now retains its outcome.
> - Control-channel withholding, delay and replay remain accepted Task 28b residuals. Root confirmation still proves only the state at read time.
> - No private operational material was found. Release artifacts and runtime behavior were not independently verified.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
---

---

## Part 2 — Responses (Opus 5.5, through a helper session)

| Finding | Response | Where |
|---|---|---|
| P238-C1 replacing the install root changes the trusted owner | **Fixed.** The verb names the item's account (`file-read file <account> <install-root> <path>`, and the same for `dist-info`). The signer signs only the snapshot's user-level account. The wrapper resolves that account in root's own `/etc/passwd` and `/etc/group`, and refuses a name that is missing, listed twice or has uid 0. The install root and the file must both belong to that uid. A swapped-in root-owned directory is refused at the install root. DESIGN's claim that only root can change the install root's owner is corrected: anyone who can write its parent can re-point the name. | `ud-root-proto/src/rootread.rs`, `ud-root/src/rootread.rs`, `ud-adapters/src/root.rs`; DESIGN 14.4, 14.5; PLAN *Review P238* |
| P238-C2 ownership does not establish access through the parents | **Fixed.** Every directory from `/` down must be searchable by the account, by a model of the kernel's mode-bit and POSIX ACL checks; an ACL that is malformed, too large or unreadable refuses. Listed venv directories must be readable and searchable, and the file must be readable by its owner bits. The new refusal is `account_access_denied`. It is a read refusal, so decision 50 applies: a ticked host falls back with the label, and an unticked host fails. The desk no longer sends the root read when the account's own read failed. | as above; `ud-exec/src/run.rs` |

### Designer's calls

- **The uid is looked up live from root's files, not frozen in the
  snapshot.** The uids the checker saw came from the account's own login,
  so a frozen uid would rest on the account's evidence. Group membership
  must be read live anyway, and an account deleted or renumbered after the
  click now fails instead of passing. Accounts known only to a directory
  service are not found, because the static wrapper has no NSS; that is
  stricter, never looser.
- **The wrapper models access instead of switching its file-system uid.**
  The test namespace maps a single uid, so a kernel-enforced switch could
  not be tested against the real wrapper. Where the model cannot know
  (capabilities, directory-service groups), it is stricter than the
  kernel. DESIGN names the one looser case: a security module (AppArmor,
  SELinux) that confines the account beyond its modes and ACLs.

### Tests

- **Root-ns, against the real wrapper:**
  - the swapped root-owned directory, as the review wrote it: the read
    succeeds, then fails at the install root after the swap;
  - a root-owned 0600 file inside the account's own install root is
    refused;
  - the 0700 parent, as the review wrote it, a mode-0000 file, and a
    root-owned venv `lib` of 0711 (searchable, not listable);
  - a 0755 directory whose ACL denies the account's group is refused, and
    reads once the ACL is removed (it fails loudly if `setxattr` fails);
  - account lookup: an unknown name, `root`, and a name listed twice.
- **The happy paths** now use an install root owned by the account, as the
  November audit noted, and their other-owner cases expect
  `account_access_denied`.
- **Unit tests:** account lookup, ACL parsing, the access decision table,
  the grammar with the account, and the signer refusing another or an
  empty account.
- **Run:** `no_root_version_read_follows_a_failed_account_read`, and the
  fallback test covers `account_access_denied`.

### Notes

- The wrapper's bytes change, so every host needs its install command run
  again; the read helper's do not.
- Astra's non-blocking notes needed no change. The control-channel
  residuals stay with PLAN Task 28b.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2338 passed,
    0 failed, 19 ignored; all 336 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both release builds and their marker scans pass, as does the privacy
    grep.
