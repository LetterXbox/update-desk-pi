# Design study: the kernel decides root's file reads (2026-11)

A design study by Opus 5.5, through a helper session, made after reviews
P238 to P241 for owner decision 60. Code was read only; nothing was built
or run. Line references are to `1ce873f`, before review P243's group-free
rule; that rule stands until the handoff is built. Decision 60 needs
Astra's agreement to the *holding* rule in section 0 before any code is
written. If Astra rejects it, login-time differences become a recorded
limit.

---

I recommend adopting the descriptor-passing redesign, but only once the owner and Astra have accepted a restated rule. Without that, no design converges, this one included. The kernel shows a descriptor's holder and sender, but never which credentials passed `open`. `fdinfo` gives only `pos`, `flags` and `mnt_id`, and the opener's `f_cred` is not exposed. The rule that can be proven is: "root reads only through a read-capable descriptor that a process running as the item's account holds and hands over."

Tags: **[code]** = checked at HEAD `1ce873f`; **[man]** = local man pages (`unix(7)`, `open(2)`, `proc_pid_fdinfo(5)`); **[recall]** = kernel knowledge, unverified here. Paths are under `update-desk/`.

## 0. The crux: holding versus credentials
- **The claim changes from "the login's credentials permit opening" to "the account holds a readable descriptor".** Present that change as the design itself, not a detail, and get it agreed before any code. Otherwise it will be round one's finding.
- **Why holding is the right rule for confidentiality.** A process of the account that holds a read-capable descriptor can read the bytes itself. Root then learns nothing that process could not read at that moment.
- **The cases where the two differ, each of which the new rule admits:**
  - descriptors held from before a permission change;
  - the account's other contexts (its user manager rather than its SSH login, which differ in PAM stack, groups and LSM label);
  - descriptors passed in from another account Pi controls;
  - descriptors from setuid helpers. **[recall, unverified]** `sg`/`newgrp` admit a member listed in `/etc/group` without a password. With subgid ranges, `newgidmap` allows `setgroups` and so dropping groups. If so, P241-C1's and P239-C1's "the account cannot read" does not even hold on stock hosts.
- **The privileged-sender case.** A setuid-root process whose real uid is the account can send with the account's uid, and the account's processes never hold the descriptor. This only matters if such a helper would deliver to a root socket and not to one the account names, since otherwise the account could receive the descriptor itself. Keeping `owned_as` (`ud-root/src/rootread.rs:810`) limits the bytes at stake to the account's own file, whose owner can `chmod u+r` it anyway.

## 1. Rendezvous
- **Root listens; the account connects.** If root connected, it would be resolving a path the account controls, or an abstract name anyone can squat.
- **The socket directory.** The unit's step creates `/run/update-desk/fd/`, root:root 0711, checked as the request directory is.
- **The socket.** It is bound as `<request-id>` with umask 0177, then `fchownat(dir, name, uid, -1, AT_SYMLINK_NOFOLLOW)` to the account's uid, mode 0600. Connecting needs write permission on the socket **[man]**. Access is granted by uid only, so the group model does not return through the rendezvous.
- **Credentials.** Use `SOCK_STREAM`: `SO_PEERCRED` is documented for connected stream sockets and gives the credentials in effect at `connect` **[man]**. Because a connected socket can itself be passed on, also set `SO_PASSCRED` and require per-message `SCM_CREDENTIALS`. Its uid is kernel-checked against the sender's real, effective or saved uid **[man]**. Both must equal the uid from root's `/etc/passwd`. `identity_of` (`:778`) is kept, but only for the uid; groups are dropped. Neither check names the opener; they limit who can deliver.
- **Binding to the signed request.** No new signed field is needed. The request id is signed and single-use, and the step accepts only a descriptor matching its own signed account, install root and path. Sending another process's descriptor, or using another request's socket, can only produce a refusal, or the right answer for that other request.
- **Ordering on the desk.**
  - `root_read_command` (`ud-exec/src/commands.rs:965`) makes the request id internally and then runs act, go and the status poll inside one `follow::root` call. `go` returns once the unit is queued (`--no-block`, `ud-root/src/systemd.rs` `submit_args`) **[code]**.
  - So: make the id first, then run two ledger commands concurrently under the item's lock. One is the root half over `control_login` (`commands.rs:472`). The other is the account half, `desk:version-fd:<n>`, over the item's `checked_login` (`commands.rs:426`).
  - The account half retries `connect` on `ENOENT`/`ECONNREFUSED` up to a bound, such as 60 s. Its exit status and output are never evidence.
- **The sender is a new `ud-xfer` operation, not the read helper.**
  - `ud-xfer` already runs as the account directly in its SSH session through `run_stream` (`ud-exec/src/account_copy.rs:454-466`) **[code]**. That is the login P241-C1 describes, and the one whose answer is being confirmed.
  - Pi's own commands run under `systemd-run --user` (`commands.rs:145`), a different PAM context. Pi can choose either one, which section 0 admits.
  - Every bundle ships `ud-xfer` with the wrapper (DESIGN 14.5 Part B2b, *a bundle needs both programs*). The sender's integrity is irrelevant to soundness, because root checks everything.

## 2. Root never blocks on, or trusts, the sender
- **Bounds.** Use a non-blocking listener; `poll` with the step's deadline; one `accept4(SOCK_CLOEXEC)`; then close the listener and unlink the socket. Use one `recvmsg(MSG_DONTWAIT|MSG_CMSG_CLOEXEC)` with a fixed small payload. Refuse `MSG_CTRUNC`, more than one rights message, or a wrong descriptor count. The only hard bound verified in code is the unit's `RuntimeMaxSec` and `SIGKILL` (`ud-root/src/rootread.rs:57-59`, `systemd.rs`). Even closing a rejected descriptor can stall: FUSE `flush` on close, or a tty drain **[recall]**. So give this verb a short `RuntimeMaxSec` (about 120 s); today every verb gets the global 900 s.
- **Order of checks, before anything that could call into a file system:**
  1. `F_GETFL`: the access mode must be `O_RDONLY` and `O_PATH` must be absent. An `O_PATH` descriptor needs no permission on the object, and `fstat` works on it **[man]**, so its dev and ino would match. Root must never reopen anything, for example through `/proc/self/fd`. Write and read-write modes are refused.
  2. `statx(fd, "", AT_EMPTY_PATH|AT_STATX_DONT_SYNC, STATX_MNT_ID)`: the mount must be in root's `Table` and not refused by `unread_fs`. A mount only visible in another namespace (a FUSE or overlay mount in a user namespace) is refused **[recall: DONT_SYNC keeps FUSE from being asked]**.
  3. It must be a regular file with one link, and its dev, ino and mount id must equal those root's own walk finds.
  4. Then root reads the size with a bounded `pread` at offset 0 and compares metadata before and after, as `read_file` does (`:929-957`).
- **The cases the brief lists:**
  - A FIFO, socket, memfd, `/proc` file or directory fails step 1 or 3.
  - The account's other files fail on dev and ino. Because the held descriptor pins the inode, its number cannot be reused **[recall]**.
  - A second hard link fails the link count.
- **Root's walk** reuses `open_parent`/`step_dir` with `who = None` (`:639`, `:678`, as `path-read`). Today `step_dir` judges search access before it looks (`:646-648`). Without the model, the refusal codes could disclose entries the account cannot search. So: receive first, walk second, and collapse every refusal after receipt into one code.
- **`dist-info` needs more than one descriptor.** Root lists `lib` and each `site-packages` itself (`names_in` `:961`, `read_dist_info` `:1033`). The sender must also pass `O_RDONLY|O_DIRECTORY` descriptors of those directories, each matched by dev and ino. Root lists through them, so the kernel has already judged read access on each.
- **Fallback must not widen.** `READ_REFUSALS` (`ud-exec/src/run.rs:1225`) includes `Io` and `AccountAccessDenied`, which the file's owner can already trigger. The new `no_descriptor` and `descriptor_mismatch` codes must stay outside it and fail the check, because withholding the descriptor is Pi's choice. Keep the rule that no root read follows a failed account read (`run.rs:1892`).

## 3. Cost in root-side surface
- **Added to the wrapper (about 400 to 600 lines):** directory and socket setup, the accept/credentials/`recvmsg` path, the descriptor checks and the `pread`.
- **Removed:** the model, which is where the findings keep coming from. That is `may` and the superset logic (`ud-root-proto/src/rootread.rs:491-552`), the groups in `identity` (`:354`), `parse_acl`, `acl_of`/`dir_access`/`grant` (`ud-root/src/rootread.rs:819-871`) and the property table. The net change is roughly neutral, and what remains is mechanical checking rather than a judgement.
- **Dependencies:** the workspace's `rustix` has only `std` and `fs` (`Cargo.toml:42`), and `nix` has no `socket` feature (`:38`). One feature on a crate already in the lock is needed; no new crate. The comment in `ud-root/Cargo.toml` gains it.
- **Static build:** AF_UNIX needs no NSS.
- **Release scans:** the root-ns namespace maps one uid, so the peer-uid check needs a test hook (like `/hook/uid-as`). It joins the scan list.
- **`ud-xfer`:** gains the sender, so its hash changes and every host's install command runs again. `ud-read-helper` is unchanged.
- **Hosts without the read helper:** the account's read fails, so no root read is sent, as today.
- **macOS:** no wrapper (it needs systemd), so the existing *not confirmed as root* label stands.
- **Tests get simpler.** They pass real descriptors (O_PATH, write-mode, FIFO, memfd, wrong inode, two descriptors, none, a timeout) instead of modelling the kernel.
- **Review rounds:** about 3 (±1), if the rule in section 0 is agreed first. Expect one round on the socket and descriptor edge cases, one on desk ordering and fallback, and maybe one on `dist-info` and refusal disclosure. Without that agreement, the count is unbounded: any login difference stays a finding.

## 4. Alternatives
- **A fork that drops to `/etc/group` credentials:** this is the same model as today in another form. It reproduces P239-C1 and P241-C1 and gives no LSM label, which P239-C2 itself rejects. Worse.
- **`runuser -l` or `setpriv --init-groups` (exec'd, uses NSS):** this runs NSS modules from a root parent, and its PAM stack (`runuser-l`) is not the SSH stack. `pam_group`, `pam_apparmor` hats and SELinux user mapping can still differ, so it is still a model of the login and the findings would continue. Worse.
- **Reading through `/proc/<pid>/root`:** this only changes the root directory. The open is still root's, with root's DAC and LSM. It answers nothing.
- **`pidfd_getfd` from the account's process:** the same semantics as passing the descriptor, but root reaches into a Pi-controlled process and depends on ptrace policy (Yama/LSM may refuse) **[recall]**. Passing over a socket is cleaner.
- **An owner-recorded limit** (with or without refusing when `nsswitch.conf` is not plain `files` or an LSM is enabled): the cheapest option. The refusal heuristics are host-configuration inference, which decision 50's reasoning avoids. This is the right fallback if the rule in section 0 is rejected.

## 5. Recommendation
Ask the owner and Astra to agree the holding rule in section 0, citing the unobservable `f_cred` and the cases listed there. Then build the redesign as above:
- `ud-xfer` sends;
- root listens on a socket owned by the account's uid, named by the request id;
- root rejects O_PATH and write-mode descriptors, checks the mount, matches dev, ino and mount id, and reads with `pread`;
- `dist-info` passes directory descriptors;
- the new refusals are outside `READ_REFUSALS`;
- the model is deleted.

If either side refuses the rule, record the gap as an owner limit instead.

Residuals to state plainly:
1. The property is about holding, not open-time credentials: whichever of the account's contexts Pi picks, held descriptors, setuid helpers and descriptors passed between Pi-controlled accounts are all admitted.
2. Pi can always withhold the descriptor. That fails the check and never falls back.
3. A rejected FUSE or tty descriptor can stall the unit until its deadline plus `TimeoutStopSec` (90 s).
4. An LSM that stops the account connecting to `/run/update-desk/fd`, or a sender in another mount namespace, fails closed (a liveness cost).
5. Unchanged: evidence still shows only the state at read time, and the control-channel residuals stay with Task 28b.

Nothing was written, built or run.