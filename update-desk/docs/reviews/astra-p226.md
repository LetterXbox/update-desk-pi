# GPT-6 Astra review P226: Task 28 Part B2c, fixes for review P225

- **Review:** GPT-6 Astra, round P226 (2026-11-08), in its own worktree,
  of `git diff e8a5fba..bd49852`: the answer to P225, made by Opus 5.5
  through a helper session. A container item is *updated* only when
  Docker's record, reported by the root wrapper's `compose-status`
  (`RepoDigests`), holds the click's target digest for the image every
  container runs. Code read only; the reviewer did not compile or run the
  tests.
- **Verdict:** **changes required**, with one finding (P226-C1, high)
  and non-blocking notes: the wrapper's replies were not authenticated,
  so the host account could rewrite them. No private operational material
  was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`bd49852`.

---

## Part 1 — Review text (P226)

> **CHANGES REQUIRED**
>
> 1. **P226-C1 — High: the host account can forge the Docker evidence accepted by the new check.**
>
>    The new comparison trusts `repo_digests` in update-desk/crates/ud-exec/src/verify.rs:351, but the wrapper’s response is unauthenticated JSON. update-desk/crates/ud-adapters/src/root.rs:1660 parses stdout; subsequent checks validate its grammar and request ID, not its origin.
>
>    **Concrete route:** on an enrolled SSH host using Bash with an account-writable `.bashrc`, Pi uses `ud_host_run` to write the target into the version file and prepend an `env` function to `.bashrc`. Subsequent SSH commands execute `cd / && env -i …` through that account’s shell (update-desk/crates/ud-adapters/src/transport/ssh.rs:45). The function forwards requests to the real `/usr/bin/env`, preserving genuine wrapper execution, but filters its stdout. For each compose report, it substitutes `<card-repository>@<target>` in `repo_digests`, leaving the real old image ID, containers, health, request ID and completion state unchanged.
>
>    Every comparison then passes: the reader reports the target, the forged digest names the correct repository, and healthy old containers match the unchanged old image ID. The item ends **updated** without updating Docker. No root access, request-key access or timing race is needed. Clearing the child environment does not prevent a function already loaded by the SSH shell from intercepting the command.
>
>    This is an existing response-transport weakness that the proposed fix still relies on, so **P225-C1 is not fully closed**. Authenticate wrapper evidence with request binding and freshness, or provide a response channel the account cannot substitute. Add a regression that alters an otherwise valid wrapper response while preserving its request ID.
>
> Non-blocking notes:
>
> - The target itself comes from the desk’s stored registry observation and is frozen by the click; dispatch checks the snapshot card’s hash. The original version-file-only route fails when wrapper evidence is authentic.
> - The new parser retains bounded capture and validated, separate arguments. Missing or mismatched digest evidence fails verification. I found no additional blocking parsing defect or private operational material in the diff.
> - Multi-architecture compatibility still needs the documented VM checks for both Docker image stores. A missing index-digest match fails safely; source inspection alone does not establish real-store compatibility.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

The coordinator directed the shape of the fix: seal the wrapper's reply envelope, not one verb, and treat an unverifiable reply as no answer. The same round also closes the matching gap for apt items, where *updated* rested on a version read run as the account.

| Finding | Response | Where |
|---|---|---|
| P226-C1 the host account can forge the Docker evidence accepted by the new check | **Every reply is signed.** Each answer the wrapper gives to an authenticated message is one line, `ud-root-reply/1 <hmac> <body>`. The body is canonical JSON of the message's kind, request id, host id, run id, item id and whole answer. The HMAC is under a per-message reply key, derived from the host's root-only request key and the message's own HMAC, so a reply opens only for the message it answers. The labels keep requests and replies apart. Refusals after authentication are sealed too; only refusals before authentication (bad frame, bad MAC, unusable key, grammar) stay unsealed. The desk counts a reply only if it opens under that key and names the same kind and ids. Anything else is `ClientError::Unverified`, which is no answer. An unverified answer to an `act` leads to a `status`. An unverified `status` or `cancel` makes the request *uncertain*: needs decision, with the lock quarantined. A forged refusal therefore never ends a command *refused* or invites a retry. Exit status and stderr drive no root-level decision. | `ud-root-proto/src/seal.rs`, `ud-root/src/lib.rs`, `ud-adapters/src/root.rs`, `ud-exec/src/commands/follow.rs`, DESIGN 14.4 *Every reply is signed* and *As built (PLAN Task 28 review P226-C1)* |
| The same route against an apt item (found while answering) | **A system item's version is read as root.** A new read-only wrapper verb, `deb-installed <pkg>…`, reports dpkg's installed record for the item's own packages. It uses fixed arguments and validated names, one package per query, at most 4 KiB and 60 seconds each, and refuses on a second line or anything malformed. The answer is signed. That root read is now required for an apt item's *updated* (after the update and each fix), *already up to date* and restore confirmation. The account's read stays only as a cross-check, and a disagreement leads to fix, restore or quarantine, never *updated*. *Already up to date* for any system item is now confirmed inside the run: for apt by the root read, for a container by a signed `compose-status`. If it is not confirmed, the item ends *not started*. An npm root-prefix item is not eligible for *already up to date* without a root read. | `ud-root/src/store.rs`, `ud-root-proto/src/{verb,reply}.rs`, `ud-exec/src/{run,prestart}.rs`, DESIGN 14.5 *As built (PLAN Task 28 review P226: a system item's version read as root)* |

### Freshness

Request ids are 128 random bits, and an `act`'s id is single-use. `status` and `cancel` reuse the id, so each reply is bound to the message's own HMAC, and every message is signed afresh. No nonce was added. Two identical messages signed in the same second would get interchangeable replies, but both ask the same question.

### Known limits (documented, not closed by this round)

- **Account-level evidence.** Pi, acting as an item's account, can forge that account's own evidence: `ud-xfer`'s answers, version readers run as the account, `systemctl --user` reads, and the exec probe. Conclusions for user-level items rest on the account's own reads until a root-read confirmation exists. This is written into DESIGN 14.5's B2 threat model. It is the first item of PLAN's Part B2d box, together with a root `file_version` read, the apt inventory used for "changed beyond the backup" (only a report, never a conclusion), and a root version read for the npm root kind.
- **No other system-item kind rests on a reader run as the account.** pip, `self_update` and `script` are never system items, and brew is user-level only.

### Tests

- `a_rewritten_compose_status_does_not_update_a_container` (the reported route), `a_genuine_reply_replayed_for_another_request_is_no_answer` and `a_sealed_reply_counts_whatever_the_exit_status`, in `run_compose.rs`.
- `a_rewritten_unit_status_does_not_update_an_apt_item`, `a_rewritten_restore_is_never_concluded_restored`, `a_forged_account_read_does_not_update_an_apt_item`, `a_forged_pre_start_read_is_never_already_up_to_date`, `a_genuine_apt_update_passes_the_root_read` and `a_system_items_up_to_date_read_is_confirmed_by_the_run`.
- `a_forged_act_refusal_is_no_refusal` in `commands.rs`, and `client_reads_only_a_reply_sealed_for_its_message` and the `seal` unit tests.
- Root-ns: `every_answer_to_an_authenticated_message_is_sealed_for_it`, `deb_installed_reads_dpkgs_record_as_root_bounded_and_sealed` and `deb_installed_refuses_bad_package_names_before_claiming`. Every answer any root-ns test reads must be sealed for its message, or be an unsealed refusal of the pre-authentication kinds.
- A mutation check: with the HMAC check disabled, the four forgery tests fail.

### Notes

- **Wire change:** the wrapper's reply format changed and the request format did not. The new bytes withdraw trust from an installed wrapper, which then answers "not current, run the install command again", and an old wrapper's unsigned answer ends the item *not started* with that text.
- **Two accepted behaviours change:** a system item that the account's read finds at the target now goes through a root confirmation, and an npm root-prefix item ends *not started: backup failed* instead of *already up to date*.
- Astra's non-blocking notes (the frozen target, the parser, multi-arch to be checked at the VM stage) needed no change.
- **Verification**, rerun by the coordinator on the build host: `cargo test --locked --workspace --no-fail-fast` gave 2259 passed, 0 failed, 19 ignored, and all 314 root-ns tests passed. fmt, workspace clippy (all targets) and `ud-root` clippy with and without hooks pass. The release builds and both marker scans pass for `ud-root` and `ud-xfer`.
