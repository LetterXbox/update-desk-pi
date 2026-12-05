# GPT-6 Astra review P263: the answer to P261 and the revised Task 28b Part 2 plan

- **Review:** GPT-6 Astra, round P263 (2026-11-15), in its own worktree,
  of `git show 2d9413e` (the fixes for P261-C1 to C4) and of the revised
  Part 2 plan in `astra-p261.md` Part 2, made by Opus 5.5 through a
  helper session. Also a confirmation of `4502ef6` (review P262). Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required.** P261-C1, C2 and C4 are closed at
  code-review level; P261-C3 stays partly open. Three medium code
  findings and four plan findings (two high, two medium). The revised
  sudo policy (P261-C5) is accepted in principle. P262's wording changes
  are confirmed. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `2d9413e`.

---

## Part 1 — Review text (P263)

> **CHANGES REQUIRED**
>
> Reviewed `2d9413e` read-only. **P261-C1, C2 and C4 are closed at code-review level**, with meaningful regression coverage. The signature proof checks actual possession and enrolment identity; exclusive staging preserves inputs across the home move; the permission snippets now run without PAM and have real unprivileged permission tests. I found no additional blocking issue in the sibling `ssh-keygen` lookup, private proof directory, or root-owned sticky `/tmp` staging. **P261-C3 remains partly open.**
>
> All references below are at `2d9413e`.
>
> **Code findings**
>
> 1. **P263-C1 — Medium: retry can permanently skip securing the archived home.**
>    Reference: `update-desk/crates/ud-root-proto/src/bundle.rs:745`.
>
>    If the swap succeeds but the old home's `chown` or `chmod` fails, the new home already satisfies `sealed_now`. On retry, `old` stays empty and the sealing branch is skipped. Installation can then report success while the archived home remains accessible under its previous permissions.
>
>    **Required:** retain enough trusted state to finish archive containment on retry, or refuse completion with explicit recovery instructions until that exact archive is verified root-owned and `0700`. Add failure-and-retry tests for both commands.
>
> 2. **P263-C2 — Medium: cleanup failure can suppress the common failure report.**
>    Reference: `update-desk/crates/ud-root-proto/src/bundle.rs:458`.
>
>    `finish` runs with `set -e` still enabled. An unsuccessful `rm -rf`—for example after a filesystem becomes read-only—can terminate the handler before it prints the unexpected-failure message and completed steps. This defeats the promised common reporting precisely when recovery information matters.
>
>    **Required:** explicitly handle cleanup errors, preserve the original failure status, and always attempt the completed-step report. Report any retained temporary directory. Add an injected cleanup-failure test.
>
> 3. **P263-C3 — Medium: partial-state records and write-failure coverage remain incomplete.**
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:785`, `update-desk/crates/ud-root/tests/root_ns.rs:19074`.
>
>    If replacing the request key succeeds but writing the host ID fails, the retained key change is omitted because both operations share a later `step`. The npm/Docker group has the same reporting pattern.
>
>    Also, the new write-failure test stops at the initial `rm` of a directory occupying `accounts.ud-new`. Removing only the explicit failed-`cat` check would leave that test passing; it does not protect the original partial-write defect.
>
>    **Required:** record independently completed mutations independently. Add a test where `cat` writes a prefix and returns failure, asserting that an existing destination remains unchanged and no success is reported. Add coverage for failure after the first write of a currently grouped step. Describe retries as idempotently repeating operations where appropriate; the script does repeat completed writes.
>
> **Part 2 plan findings**
>
> 4. **P263-C4 — High: polkit authentication is assumed without checking its PAM service.**
>    References: `update-desk/docs/reviews/astra-p261.md:181`, `update-desk/docs/reviews/astra-p261.md:204`.
>
>    The PAM recognizer covers `su`, `su-l`, `sudo` and `sudo-i`, but not polkit's authentication stack. A host can retain the accepted rules and `auth_admin` action defaults while `/etc/pam.d/polkit-1` accepts authentication through `pam_permit`. The stated password barrier then does not exist.
>
>    The action policy also leaves `allow_active` unchecked without establishing that an enrolled account cannot execute through an existing local user session or user manager.
>
>    **Required:** recognize polkit's actual authentication service and includes, refusing unsupported forms. Check every reachable subject class, including active sessions, or establish and enforce their exclusion. Add permissive-polkit-PAM and active-session fixtures.
>
> 5. **P263-C5 — Medium: the persistence recognizer rejects the stock template needed by the retirement design.**
>    References: `update-desk/docs/reviews/astra-p261.md:225`, `update-desk/docs/reviews/astra-p261.md:255`.
>
>    Debian's stock `user@.service` contains `User=%i`. Scanning every unit file and refusing every such specifier therefore rejects a minimal Debian host even after `user@<control-uid>.service` is masked. The blanket "every check passes" statement is incorrect.
>
>    **Required:** define a narrow recognized form for the stock user-manager template, its effective overrides, and the persistently masked control instance. Continue refusing unknown templates. Test that the supported masked configuration passes and an unmasked or altered control instance fails.
>
>    Running installation outside the control session and masking its user manager is otherwise a viable approach, subject to the stated real-SSH VM gate.
>
> 6. **P263-C6 — High: `version-run` can verify a different executable from the card's.**
>    Reference: `update-desk/docs/reviews/astra-p261.md:284`.
>
>    Existing `registry_version` cards support an explicit executable path. A card naming `/opt/vendor/node` must not be confirmed by resolving `node` to `/usr/bin/node`, even when the latter passes all ownership and package checks. That could report a successful update while the selected installation remains old. The proposed `{file}` substitution belongs to the hash registry, not the version entries.
>
>    **Required:** specify the version-registry category, exact card executable selection, registered argv, output stream and parser. Honor the explicit path under the required checks, or refuse that reader; never substitute a PATH executable. Bind the sealed evidence to that selection. Test two installations with different versions.
>
> 7. **P263-C7 — Medium: reading 64 KiB does not bound the reader's output file.**
>    Reference: `update-desk/docs/reviews/astra-p261.md:310`.
>
>    A faulty reader can write far more than 64 KiB during ten seconds, exhausting storage even though the wrapper subsequently reads only the first 64 KiB. `MemoryMax` does not cap the regular output file.
>
>    **Required:** enforce a write/capture bound for stdout and stderr, reject overflow rather than parse a truncated answer, and specify cleanup after overflow. Test a continuously emitting reader and verify bounded storage plus complete process cleanup.
>
> P261-C5's revised sudo policy is acceptable in principle: it rejects passwordless authority regardless of command and constrains authentication and caching. The PAM/rule recognizer direction is conservative, but the polkit coverage above remains incomplete.
>
> **P262 confirmation:** `4502ef6` correctly applies all four wording changes in `update-desk/docs/DESIGN.md:8430` and the decision 60 row (`update-desk/docs/DESIGN.md:5263`): LSM restrictions survive permissive modes, the UID mismatch has its own confidentiality consequence, owner acceptance remains pending, and the fallback is the operative decision.
>
> I found **no private operational material in the diff**. No files were edited or committed; no builds or tests were run.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Code findings C1 to C3 are answered in the working tree on top of
`1acd33a`, for review. DESIGN 14.4 *Answer to review P263* has the detail
and the tests. The plan findings C4 to C7, the root-equivalent routes from
the coordinator's question, and owner decision D22 revise the Part 2 plan
of `astra-p261.md` Part 2, below. Nothing of the plan is built.

### Code findings

- **P263-C1 (Medium) — answered.**
  - The old home's exact path is recorded in a root-only file before the
    move (`/var/lib/update-desk/seal-archive`, 0600).
  - Every sealing run checks that record in its preflight and finishes
    that archive first: `chown`, `chmod`, then a `stat` that must read
    root's, 0700. Only then is the record removed.
  - A retry while the cause remains refuses, although `sealed_now` holds.
    A rollback removes the record.
  - The directories are now made before the account steps, so the
    record's directory exists.
  - Tests: a failing `chown` and a failing `chmod`, each failing on the
    first run, refusing on a retry, and succeeding with the archive at
    0700 once the cause is gone.
- **P263-C2 (Medium) — answered.**
  - `finish` runs with errexit off and judges each removal by whether the
    directory is still there.
  - It keeps the status it was called with, always reports the failure
    and the steps done, and names any temporary directory it kept, after
    a success too.
  - Test: an `rm` that cannot remove the inputs' directory, after a
    failure and after a success.
- **P263-C3 (Medium) — answered.**
  - The request key, the host id, each npm file and the Docker file are
    steps of their own.
  - The new test uses a `cat` that writes a prefix and returns failure:
    the host id already there is unchanged, no draft is left, nothing
    reports success, and the request key is named done on its own.
    Without `put`'s checks the prefix would have replaced the file, so the
    test fails then.
  - A second test cuts the Docker write short after both npm files.
  - The wording now says a retry repeats every step idempotently.

### The revised Part 2 plan

*Superseded on 2026-11-16 by PLAN Task 28b Part 2, written to the
contract of reviews P288 and P290. That plan's* Kept *and* Removed *lists
trace each item below. This text is kept as the record of what was
reviewed.*

These stand as before:
- separation is per host;
- every check is root's, in the wrapper's accounts check, and repeated at
  each system item's pre-start check;
- a recogniser accepts only reviewed forms, and refuses what it does not
  know or cannot read.

**"Every check passes on stock Debian" is withdrawn.** What a stock
minimal Debian 13 server is *expected* to show is stated, below, as an
expectation until the VM stage.

#### P263-C4: polkit's own authentication, and every subject class

- **polkit's PAM service.** With polkitd present, `/etc/pam.d/polkit-1`
  and everything it includes must be a reviewed form, line by line. The
  first reviewed form is Debian 13's: `@include common-auth`,
  `common-account`, `common-password`, the two `pam_env` session lines
  and `common-session-noninteractive`. The included `common-*` files are
  held to the same forms as `su`'s.

  A `pam_permit`, a `sufficient` module before `pam_unix`, a success jump,
  `pam_succeed_if`, or any unknown module or control refuses. This is what
  makes `auth_admin` mean an administrator's password.
- **Every subject class.** For each reviewed action:
  - `org.freedesktop.policykit.exec`;
  - `org.freedesktop.systemd1.manage-units`, `manage-unit-files` and
    `reload-daemon`;
  - `org.freedesktop.machine1.*`;
  - `org.freedesktop.login1.set-user-linger`.

  `allow_any`, `allow_inactive` **and `allow_active`** must each be `no`,
  `auth_admin` or `auth_admin_keep`.
- **Active local sessions are excluded as well, and that is enforced.**
  Running as an account, Pi could reach a process of that account's own
  local session: by ptrace, `/proc/<pid>/mem`, or its session bus. It
  could then act in that session, an `auth_admin_keep` grant made there
  included. So:
  - root's check reads logind's session records (`/run/systemd/sessions`);
  - a host where Pi's account or an enrolled user account has a local,
    seat-bound session, active or not, is *not separated* while it lasts;
  - each item's pre-start check refuses to start an item of an account
    with one.

  **Designer's call:** remote SSH sessions are allowed. polkit judges
  them under `allow_any`, which is checked above.
- **Fixtures:**
  - a `polkit-1` stack with `auth sufficient pam_permit.so`: refused;
  - one that includes an altered `common-auth`: refused;
  - `allow_active=yes` on `manage-units`: refused;
  - a logind session record of an enrolled account, `Remote=no` with a
    seat, `Active=yes`, and also `Active=no`: refused, and the item's
    pre-start refused;
  - the stock forms with only remote sessions: accepted.

#### P263-C5: the stock user-manager template, and the masked control instance

- **The one template with `User=%i` that is accepted** is the stock
  `user@.service`, under all of these:
  - the file is the `systemd` package's own and unmodified (`dpkg -S`,
    `dpkg --verify`);
  - its drop-ins are the package's own unmodified ones, or reviewed forms
    of an administrator's (none at first);
  - an unknown drop-in in `/etc/systemd/system/user@.service.d/` or under
    `/run` refuses.
- **The control account's instance** must be persistently masked:
  - `/etc/systemd/system/user@<control-uid>.service` is a link to
    `/dev/null`;
  - `user@<control-uid>.service.d/` holds no drop-in anywhere on the
    search path;
  - no unit is linked as that instance.

  A mask only in `/run` does not count.
- **Every other unit file or drop-in with a specifier in `User=` refuses**,
  as planned. So does a `User=` that names the control account or its uid.
- **Tests:**
  - the stock template with the control instance masked: accepted;
  - unmasked: refused;
  - masked only in `/run`: refused;
  - a drop-in for that instance: refused;
  - the template modified (a `dpkg --verify` difference): refused;
  - another template with `User=%i`: refused.

#### P263-C6: version-run verifies the card's executable, never another

- **Category.** The verb takes only a `ProbeRegistry` **version** entry:
  the program's name, its argv after the executable, its output stream
  (stdout or stderr) and its parser. There is no `{file}`, which belongs
  to the hash entries.
- **Which executable.** It is exactly the one the card selects, never a
  substitute:
  - A card that names a path. Step 2 refuses `registry_version` with a
    path today (`a card cannot supply the program's path`), and the verb
    keeps that: a reader that names an explicit path is not run through
    `version-run`, and **keeps the host outside the claim** for that item.
    Lifting this needs its own review, honouring that exact path under
    the same checks.
  - A card that names a program only. The executable is the one the
    checker bound when the card was checked: `bound_program`, the first
    root-owned regular executable on the fixed `PATH`. The signed request
    carries that absolute path, and the wrapper runs exactly that path.
    It looks nothing up on a `PATH`: a different file, or none, at that
    path is a refusal.
- **Checks on that path:**
  - a regular file of root's, writable by no group or other;
  - every directory above it likewise;
  - owned by an installed package and unmodified;
  - a `#!` interpreter held to the same checks;
  - its device and inode checked again, between the check and the run,
    through the opened descriptor, and the program executed through that
    descriptor (`execveat` with `AT_EMPTY_PATH`).
- **Evidence bound to the selection.** The sealed outcome names:
  - the absolute path, the executable's SHA-256 and its device and inode;
  - the registry entry's name and a hash of its argv, stream and parser;
  - the stream captured.

  The desk accepts the outcome only when each matches its own request,
  and the snapshot card's program and bound path.
- **Test:** two installations of one program at different versions, both
  root's and packaged (`/usr/local/bin/demo` reporting 2.0 and
  `/usr/bin/demo` reporting 1.0):
  - a card bound to `/usr/local/bin/demo` is confirmed at 2.0 and never
    at 1.0;
  - a request naming `/usr/bin/demo` reads 1.0, and the desk refuses it
    for that card;
  - removing `/usr/local/bin/demo` makes the run refuse, never fall back
    to `/usr/bin/demo`.

#### P263-C7: bounded output

- **Captured by a bounded reader, never a file.** The unit runs the
  wrapper's own fixed step (`ud-root version-capture <id>`, reachable only
  inside the request's unit, as `apt-step` is). It starts the program with
  stdout and stderr as pipes, and reads each into memory up to 64 KiB.
  - **On overflow** of either, or past `RuntimeMaxSec`, it kills the
    program's process group, records `output_overflow` or `timed_out`, and
    parses nothing. A truncated answer is never read.
  - **Storage** is only the outcome the step writes, at most the bounded
    record.
  - **Writes elsewhere:** the program cannot write `/`
    (`ProtectSystem=strict`). Its private `/tmp` is a tmpfs of 1 MiB
    (`TemporaryFileSystem=/tmp:size=1M`), and `LimitFSIZE=1M` bounds any
    file it writes.
- **Cleanup:**
  - `KillMode=control-group` and `SendSIGKILL=yes` end every process of
    the unit when the step exits;
  - `--collect` unloads it;
  - the dynamic user leaves no file;
  - the step's exit and the unit's end are recorded, as for any request.
- **Test** (root-ns, with the systemd stub):
  - a reader that writes without end, to stdout and to stderr in turn;
  - the outcome is `output_overflow` with no version;
  - the step's memory and the outcome stay bounded, and no file grows;
  - no process of the reader remains once the step has exited.

#### Root-equivalent routes (coordinator's question, now part of the plan)

These checks apply to **Pi's account and every enrolled account Pi runs
as**. They are conservative refusal lists, never proof.
- **Socket groups, judged at the socket.** Root reads the owner, mode and
  ACL of each known control socket:
  - `docker` and rootful `podman` (`/run/docker.sock`,
    `/run/podman/podman.sock`);
  - `containerd` (`/run/containerd/containerd.sock`);
  - `lxd` and `incus` (their `unix.socket`s);
  - `libvirt` (`/run/libvirt/libvirt-sock`).

  The host is refused if such an account can connect to one, by owner,
  group or ACL.
- **Groups by membership:** `disk`, `staff`, gid 0 (`root`) and `shadow`.
  On the desk's own machine, Part 3 adds `adm` and `systemd-journal`. The
  memberships hold only where `/etc/group` is authoritative, so the
  recogniser also requires:
  - the `group:` line of `/etc/nsswitch.conf` in a reviewed form (`files`,
    optionally `systemd`);
  - no `pam_group` in any recognised stack.

  Otherwise it refuses. Membership of `sudo`, `wheel` or `admin` is judged
  by the sudo policy, not refused.
- **setuid, setgid and file-capability programs** on every local file
  system not mounted `nosuid`: each must be packaged, unmodified, and on a
  reviewed list (`sudo`, `su`, `passwd`, `chsh`, `chfn`, `gpasswd`,
  `newgrp`, `mount`, `umount`, `pkexec`, `ssh-keysign`, `fusermount3`, the
  D-Bus launch helper, `ping` with `cap_net_raw`, and the like). Anything
  else refuses.
- **Root-trusted places these accounts could write:**
  - root's `PATH` directories, `/etc` and its trusted subtrees (`cron*`,
    `systemd`, `profile.d`, `ld.so.preload`, `ld.so.conf.d`, `sudoers.d`,
    `pam.d`, `polkit-1`, `udev`);
  - `/usr/local`, root's home, and the unit directories.

  Every component must be root's and not writable by group or others. The
  only exception is a group shown above to hold no account Pi runs as.
  An ACL naming such an account refuses.

#### A root-equivalent enrolled account: owner decision D22

- **Default (planned): the host is not separated**, whenever any check
  above, or the sudo policy, finds an enrolled account Pi would run as
  root-equivalent. The reason names the account and the route.
- **Alternative, awaiting the owner's decision D22, not to be built
  before it:**
  - the account's own items become watch-only, and the rest of the host
    may stay separated;
  - root sets a per-account *root-equivalent* flag at each probe and each
    pre-start check;
  - a step-7 sub-check makes that account's items monitor only;
  - run admission refuses any command, backup or restore whose item
    account carries the flag.

  The code reading behind it found that no Pi-chosen code runs as such an
  account outside its own items' runs. Exploration and discovery use the
  host card's own login, scheduled card readers run through the
  transport login, and every `checked_login` path belongs to a clicked
  item's run (the line references are in the coordinator's record of the
  question). **Recorded limit:** Pi, as its own account or as another
  enrolled account, can still leave data in shared writable places
  (`/tmp`, group-shared directories) that the flagged account's own
  software later reads.

  **Its cost to the owner:** the owner's own apps become watch-only on
  any host where the owner's account is root-equivalent, for example in
  `docker` or with passwordless sudo.

#### Expectations for a stock minimal Debian 13 server (to confirm at the VM stage)

Expected to pass:
- stock `sudoers` and `Defaults`;
- the stock `sudo`, `su`, `polkit-1` and `common-*` PAM files;
- no polkitd, or polkitd with only reviewed rules;
- the stock `user@.service` with the control instance masked;
- only packaged setuid programs;
- `nsswitch.conf` with `group: files systemd`;
- cron and units that run as root or as service accounts;
- remote sessions only.

**Expected to fail**, as a stated reason on the host, where:
- an enrolled account has passwordless sudo, or belongs to `docker`,
  `lxd`, `incus`, `libvirt`, `disk` or `staff`;
- PAM uses directory services, or `nsswitch.conf` names `sss` or `ldap`
  for groups;
- polkitd carries unreviewed rules;
- an enrolled account has a local seat session;
- sudo, PAM or units are customised beyond the reviewed forms.

None of this is confirmed until the VM stage runs it.
