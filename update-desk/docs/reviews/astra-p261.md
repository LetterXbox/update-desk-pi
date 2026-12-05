# GPT-6 Astra review P261: the answer to P260 and the Task 28b Part 2 plan

- **Review:** GPT-6 Astra, round P261 (2026-11-15), in its own worktree,
  of `git show 89c6a32` (the fixes for P260-C1 to C3) and of the Part 2
  plan in `astra-p260.md` Part 2, made by Opus 5.5 through a helper
  session. Code read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required.** P260-C2 is closed; P260-C1 is only
  partly closed and P260-C3 stays open. Four code findings (one high,
  three medium) and five plan findings (three high, two medium). The
  `*` password field is accepted, subject to real SSH validation. No
  private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `89c6a32`.

---

## Part 1 — Review text (P261)

> **CHANGES REQUIRED**
>
> Reviewed `89c6a32`, read-only. **P260-C1 is only partially closed:** the stale-`.pub` mismatch now has meaningful regression coverage, but possession remains unproved. **P260-C2 is closed:** exclusive staging removes the unrelated-directory deletion, and its test would catch that regression. **P260-C3 remains open:** the new checks help, but the recovery claim exceeds the implementation.
>
> Code findings:
>
> 1. **P261-C1 — High: the private-key header is not proof of a usable matching private key.**
>    References: `update-desk/crates/ud-adapters/src/capability.rs:562`, `update-desk/crates/ud-web/src/routes/install.rs:135`, `update-desk/crates/ud-adapters/src/capability.rs:1261`.
>    The parser returns immediately after the outer public blob. Missing, corrupt or inconsistent private material still passes; the positive fixture deliberately contains invalid private material. If the identity changes after enrolment, bundle generation uses the stored enrolment without a fresh login and can replace all authorized keys with an unusable key. The assertion that enrolment/probing necessarily catches this first is therefore false.
>    **Required:** establish possession of the matching private key when authorizing a sealing bundle, through cryptographic validation/signing or suitably bound authentication. Add valid-key fixtures and rejection cases for missing, corrupt and inconsistent private material, including replacement after enrolment. Also correct "reads nothing of the private part": the implementation reads and base64-decodes the whole file.
>
> 2. **P261-C2 — Medium: moving the home first can invalidate already-checked installation inputs.**
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:650`, `update-desk/crates/ud-root-proto/src/bundle.rs:687`.
>    Running with absolute input paths beneath the control home passes both hash checks. Sealing then moves those files away, so the subsequent wrapper/helper copy fails after changing the accounts and home. Repeating the same command cannot complete it because its input paths no longer exist.
>    **Required:** retain verified inputs through open descriptors or trusted staging before moving the home, or reject this arrangement before mutation. Add a regression case using absolute input paths inside the displaced home.
>
> 3. **P261-C3 — Medium: failure reporting and checked writes are incomplete.**
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:468`, `update-desk/crates/ud-root-proto/src/bundle.rs:681`, `update-desk/crates/ud-root-proto/src/bundle.rs:745`, `update-desk/crates/ud-root-proto/src/bundle.rs:754`.
>    Bare `mkdir`, `cat`, `chmod` and `mv` failures can exit through `set -e` without invoking `fail`. Conversely, calling `put` under `|| fail` suppresses errexit inside that function: a failed or partial `cat` can be followed by successful `chmod` and `mv`, installing incomplete content and reporting success. Completed mutations are also omitted when, for example, the second `enable-linger` fails—the step is recorded only after the entire loop.
>    **Required:** explicitly check each write and route failures through common reporting; record partial operations accurately. Test write failure, partial lingering, failed home placement and failed rollback. The current `usermod` failure test exercises neither the swap rollback nor these paths. Narrow the recovery wording where interrupted or partially successful external tools prevent stronger guarantees.
>
> 4. **P261-C4 — Medium: the "write-free" preflight invokes PAM, and its tests do not exercise Pi's permissions.**
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:603`, `update-desk/crates/ud-root/tests/root_ns.rs:18622`.
>    `runuser` opens a PAM session. A configured `pam_mkhomedir` or `pam_exec` can change the host before the shell's read-only checks run; a later refusal then contradicts "nothing changed." The test stub merely removes `runuser`'s arguments and executes as the test's root identity, so it cannot establish rejection of a home or `.ssh` unwritable by Pi.
>    **Required:** use a permission-check mechanism without PAM session side effects, or explicitly constrain and verify the supported session configuration. Add tests using genuinely dropped credentials for unwritable home and `.ssh` cases.
>
> Part 2 plan findings:
>
> 5. **P261-C5 — High: the sudo policy misses indirect routes through root.**
>    Reference: `update-desk/docs/reviews/astra-p260.md:162`.
>    A user rule such as `(root) NOPASSWD: /usr/bin/systemd-run` passes the stated exclusion of run-as control or `ALL`, yet permits launching a process with `--uid=control`. Root shells, interpreters and privileged file writers provide other routes. A nominal password rule can also be effectively passwordless through `!authenticate`, exemptions or the sudo PAM stack.
>    **Required:** judge effective authority and authentication, including indirect root routes. Permit password-protected rules only under a defined, verified authentication/cache policy. Ordinary sudo-group membership need not itself be refused, but "password rules otherwise stay allowed" is insufficient.
>
> 6. **P261-C6 — High: textual PAM/polkit screening cannot establish the claimed absence of authorization routes.**
>    Reference: `update-desk/docs/reviews/astra-p260.md:173`.
>    A PAM stack can ignore `pam_unix` failure and grant success afterwards; checking only success *before* `pam_unix` misses it. A readable JavaScript rule can compute an action name or return `YES` without naming any listed action. The listed polkit actions also omit routes such as unrestricted `pkexec`. Lack of a terminal is not proof that authorization is unavailable.
>    **Required:** accept explicitly supported, reviewed policy forms and refuse unknown modules, control flow, rules and authorization sources. Include effective sudo authentication and indirect polkit routes. Textual inspection is acceptable as a conservative recognizer; it must not treat "no suspicious text found" as proof.
>
> 7. **P261-C7 — High: persistence checks omit mechanisms that can restart control code after a clean probe.**
>    References: `update-desk/docs/reviews/astra-p260.md:185`, `update-desk/crates/ud-root-proto/src/bundle.rs:650`.
>    A system crontab entry in `/etc/cron.d` can run as control while its personal crontab, `at` queue and current process list are empty. Checking only loaded systemd units similarly misses future activation of an unloaded service. Also, the existing rename does not make the retained home root-owned, contrary to the plan's archive assumption.
>    **Required:** cover system cron and supported future systemd activation sources, or refuse unsupported persistence configurations. Specify root-only containment for archived jobs and code. Test a delayed job firing after an initially clean probe.
>
> 8. **P261-C8 — Medium: process retirement needs a viable SSH/session transition.**
>    Reference: `update-desk/docs/reviews/astra-p260.md:142`.
>    Refusing unrelated control processes is conservative and sound. However, disabling lingering does not prevent a subsequent SSH login's `pam_systemd` from starting `user@UID.service` outside the probe session. Killing every existing control session can also terminate the session carrying the installer.
>    **Required:** define how installation survives retirement and how supported SSH logins avoid restarting control user services. Exempt only the verified probe execution chain, not arbitrary processes sharing a session ID. Concurrent desk logins causing temporary refusal are an acceptable recorded availability limit; serialize them where practical.
>
> 9. **P261-C9 — Medium: the executable-reader proposal needs a complete isolation and evidence contract.**
>    Reference: `update-desk/docs/reviews/astra-p260.md:195`.
>    `DynamicUser=yes` is a reasonable foundation, but filesystem read-only protection does not prevent commands sent through exposed Unix sockets. If "no network" means only a private network namespace, pathname sockets under `/run` remain a possible side-effect route. Sealing output also authenticates its origin, not the truth of an arbitrary Pi-selected program's answer.
>    **Required:** specify approved executable/argv selection, executable and ancestor ownership, environment and working directory, IPC isolation, resource/output bounds and complete process cleanup. Preserve the stricter registry-reader constraints already described in `update-desk/docs/DESIGN.md:14964`. Record inaccessible home-dependent readers and executable self-reporting as limits; unsupported readers must keep the host outside the claim.
>
> The proposed **`*` password field is acceptable** for the supported Linux configuration, subject to real SSH validation with and without PAM. Avoiding `!` for non-PAM OpenSSH compatibility is reasonable. Neither marker proves that alternative PAM/NSS authentication routes are disabled.
>
> I found **no private operational material in the diff**: no private host addresses, real credentials or private operational paths. No files were edited or committed, and no builds or tests were run.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

The code findings C1 to C4, and Part 1's share of C7, are answered in the
working tree on top of `ccf6f20`, for review; DESIGN 14.4 *Answer to
review P261* has the detail and the tests. The plan findings C5 to C9
revise the Part 2 plan of `astra-p260.md` Part 2, below. Nothing of the
plan is built.

### Code findings

- **P261-C1 (High) — answered.**
  - **Possession is proved by a signature.** OpenSSH's `ssh-keygen`, the
    one beside the desk's checked `ssh`, signs a fresh random challenge
    with the private key file, and `ssh-keygen -Y verify` checks the
    signature against the `.pub` key alone.
  - **Bound to enrolment:** the key must also be the one the capability
    record was made with, so a pair replaced after enrolment is refused
    until a re-check logs in with it.
  - **Encrypted keys** are refused, as the desk's `ssh` (no agent,
    `BatchMode`) cannot use them.
  - **Why signing:** it fails for any private part that is missing,
    corrupt, inconsistent or another key's. It covers every key type, and
    it needs no host to answer.
  - **The wording is corrected:** the file is read and decoded whole,
    into zeroized memory.
  - **Tests** use real Ed25519 and ECDSA keys, with every rejection case
    you named.
- **P261-C2 (Medium) — answered.** The verified inputs are copied,
  re-checked, into a root-only directory (`mktemp -d` in a sticky `/tmp`
  of root's) before anything changes, and installed from there. The root-ns
  regression test gives the inputs as absolute paths inside the home that
  moves.
- **P261-C3 (Medium) — answered.**
  - Every change is checked, and one exit handler reports every way out,
    a command failing where no check expected it included.
  - `put` cannot install a failed or short write. The test that shows it
    would have passed as a success before.
  - Steps are recorded per directory and per account's lingering.
  - Tests: a write that fails, partial lingering, a failed placement and
    its rollback, and a failed rollback.
  - The recovery wording is narrowed: running the command again repeats
    what is not done, unless a tool stopped half way, which must be fixed
    first.
- **P261-C4 (Medium) — answered.** `setpriv` (uid, gid, groups, no
  capabilities, no new privileges) replaces `runuser` and opens no PAM
  session. The two snippets are constants, run in a unit test with the
  test's own unprivileged credentials playing Pi's: an unwritable home and
  `.ssh` are refused by the kernel, not by a stub. The root-ns stub only
  forwards, and the test says so.

### Plan findings: the revised Part 2 plan

*Superseded on 2026-11-16 by PLAN Task 28b Part 2, written to the
contract of reviews P288 and P290. That plan's* Kept *and* Removed *lists
trace each item below. This text is kept as the record of what was
reviewed.*

Unchanged from `astra-p260.md` Part 2:
- separation is a per-host claim;
- a host failing any item below is *not separated*, with the reason;
- its system items are monitor only;
- neither 14.4's boundary nor the P229 closure is claimed for it.

New: **the system-item pre-start check asks for the accounts check
again**, so the claim holds at the click, not only at the last re-check.

Every check is root's, in the wrapper's accounts check. It is a
**recogniser**:
- it accepts only reviewed forms;
- it refuses what it does not recognise, and what it cannot read;
- finding no suspicious text is never taken for proof.

#### P261-C5: sudo, judged by effective authority and authentication

- **Source.** `sudo -ll -U <account>` as root, under `LC_ALL=C`, for
  Pi's account and each enrolled user account. The long form lists each
  entry's run-as users, options and commands, aliases expanded. `sudo` is
  a new fixed executable of the wrapper.
- **Pi's account:** exactly "not allowed to run sudo". Any entry refuses.
- **An enrolled user account:**
  - **No entry usable without its password.** Refused: an entry with
    `NOPASSWD`, `!authenticate`, or any option or tag the recogniser does
    not know, **whatever its command**. No command is classified as safe:
    root `systemd-run`, a shell, an interpreter, an editor or a file
    writer each reaches the control account, and a list of them could
    never be complete.
  - **Password entries are allowed only under a verified authentication
    policy:**
    - the `Defaults` that apply are within a reviewed set, the stock
      Debian ones: `env_reset`, `mail_badpass`, `secure_path=…`,
      `use_pty`;
    - `timestamp_type` is absent or `tty`, so a cached credential stays
      with its terminal session, which Pi's session is not. Refused:
      `timestamp_type=global` or `ppid`, `!tty_tickets`, `!authenticate`,
      `targetpw`, `rootpw` and `runaspw`, and any unknown `Defaults`;
    - `sudo`'s PAM stack (`/etc/pam.d/sudo` and its includes) is a
      reviewed form (C6);
    - the account's `/etc/shadow` field holds a password hash, not empty
      and not locked: an empty password with `nullok` would be no
      password.

  Ordinary `sudo` group membership with a password passes.

#### P261-C6: PAM and polkit, a conservative recogniser

- **PAM.** The services that could switch to the control account without
  its password are `su`, `su-l`, `sudo` and `sudo-i`, and whatever they
  include.
  - Each must be a reviewed form, line for line: type, control, module and
    arguments, comments and blank lines aside. The first reviewed forms
    are Debian 13's stock files and its `common-auth`, `common-account`
    and `common-session`, as `pam-auth-update` writes them by default.
  - Refused: any other module, control value, `[…]` jump or include,
    `substack` included, and any file that cannot be read.
  - With these forms, `su <control>` reaches `pam_unix` (only root passes
    `pam_rootok`), and the control account's `*` field fails it.
  - A host with `pam_sss`, `pam_ldap`, `pam_systemd_home` or the like is
    outside the claim.
- **polkit.**
  - **polkitd absent** (no `polkit.service` unit, no `polkitd`): no polkit
    route exists, `pkexec` included, since `pkexec` needs the daemon.
  - **polkitd present:**
    - every file in `/etc/polkit-1/rules.d` and
      `/usr/share/polkit-1/rules.d` must be byte for byte one of a
      reviewed list (SHA-256, starting with Debian 13's
      `50-default.rules`), since a JavaScript rule can compute any
      result. Any other rule refuses;
    - `/etc/polkit-1/localauthority` holds no `.pkla`;
    - the reviewed actions that run code as another user or manage units
      have implicit defaults no weaker than `auth_admin` for
      `allow_any` and `allow_inactive`: `org.freedesktop.policykit.exec`
      (`pkexec`), `org.freedesktop.systemd1.manage-units`,
      `manage-unit-files`, `reload-daemon`, `org.freedesktop.machine1.*`
      and `org.freedesktop.login1.set-user-linger`. A missing or extra
      definition refuses.

    `auth_admin` needs an administrator's password, which Pi does not
    have; whether an agent or a terminal exists is not relied on.

#### P261-C7: persistence

- **System cron.** `/etc/crontab`, every file in `/etc/cron.d`, and
  `/etc/anacrontab` are parsed. Refused:
  - any entry whose user field is the control account, by name or uid;
  - any line the parser does not recognise;
  - a personal crontab of the control account
    (`/var/spool/cron/crontabs/<control>`, `/var/spool/cron/<control>`);
  - an `at` job of its uid (`/var/spool/cron/atjobs`, `/var/spool/at`);
  - the spool directory of any other cron or `at` implementation.
- **systemd's future activation.** Every unit file and drop-in on the
  system search path is read: `/etc`, `/run` (`transient` and generator
  output included), `/usr/local/lib`, `/usr/lib` and `/lib`'s
  `systemd/system`. Refused:
  - any unit whose `User=` names the control account or its uid;
  - any `User=` with a specifier (`%i` and the like), since a template
    could be started as the control account;
  - a file that cannot be read.

  This covers socket, timer and path activation, since what runs is the
  service's `User=`. Global user units do not matter once the control
  account's user manager is retired (C8).
- **Containment.**
  - Built now: the old home is root's, 0700.
  - Part 2's install moves the control account's crontab and `at` jobs
    into `<old home>/retired-jobs/`, root's, and they never run.
- **Test** (root-ns):
  - a probe that passes, then an `at` job of the control uid and a
    `cron.d` line naming it, each added later and not yet fired: the next
    probe, and the pre-start check, refuse;
  - a template unit with `User=%i` refuses too.

#### P261-C8: sessions and process retirement

- **The install survives.** It refuses to run inside a session of the
  control account: no process on its own ancestry has the control uid. It
  also refuses while any wrapper request is claimed, launching or
  started, so no update is cut short; the owner runs it again later.
- **Retirement**, as steps:
  1. turn lingering off for the control account;
  2. mask its user manager (`systemctl mask user@<uid>.service`), so a
     later SSH login's `pam_systemd` cannot start one;
  3. stop the manager, end its sessions (`loginctl terminate-user`);
  4. wait up to 30 s for no process of the uid to remain, then send
     `SIGKILL` to any that do;
  5. empty `.cache/update-desk` and build it again. The desk forgets the
     host's staged read helper when it first records a separation.

  The control account needs no user manager once Pi's commands leave it.
  **The VM stage must show** that an SSH login still succeeds with
  `user@<uid>.service` masked.
- **Only the verified probe chain is exempt.** Root's check walks the
  wrapper's own ancestry (`/proc/<pid>/stat`):
  - `sudo` (root);
  - the shell (control uid, its executable `/bin/sh`'s target);
  - the `sshd` session process (control uid, its executable `sshd` or
    `sshd-session`), under a root `sshd`.

  Any other process of the control uid is a breach. Sharing a session id
  exempts nothing.
- **Concurrent desk logins.** The desk serialises its own calls through a
  host's control login while a probe or pre-start check is in flight. A
  refusal still met is a recorded availability limit: *re-check*.

#### P261-C9: the executable reader, a full contract

A system item's executable version reader runs only through a new wrapper
verb, `version-run`, under this contract (the constraints of DESIGN
14.5's *A sound way to confirm `registry_version` as root* kept):
- **argv:**
  - only a built-in `ProbeRegistry` entry's argv, `{file}` replaced by a
    path the snapshot card names that passes the path grammar and the
    denylist;
  - the program resolved by the wrapper on a fixed `PATH`; nothing of
    the argv comes from Pi;
  - the signer allows it for the item's card alone.
- **The executable:**
  - a regular file, root's, writable by no group or other, every
    directory above it likewise (the wrapper's executable check);
  - owned by an installed package and unmodified (`dpkg --verify` of
    that path);
  - a `#!` script's interpreter passes the same checks.
- **Environment:** empty but `PATH` and `LANG`; `HOME=/nonexistent`;
  working directory `/`; stdin `/dev/null`.
- **Isolation** (a transient unit):
  - `DynamicUser=yes`, `NoNewPrivileges=yes`, an empty
    `CapabilityBoundingSet`;
  - `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`,
    `PrivateDevices=yes`, `PrivateIPC=yes`, `PrivateNetwork=yes`;
  - `RestrictAddressFamilies=none`, so no socket can be made, a pathname
    socket under `/run` included, the system bus too, plus
    `InaccessiblePaths=/run /var/run` as belt and braces;
  - `RestrictNamespaces=yes`, `LockPersonality=yes`,
    `ProtectKernelTunables=`, `ProtectKernelModules=`,
    `ProtectControlGroups=yes`, `SystemCallFilter=@system-service`.
- **Bounds:** `RuntimeMaxSec=10` (the checker's 10 s), `TasksMax=32`,
  `MemoryMax=256M`, output to a root file read at most 64 KiB.
- **Cleanup:** `KillMode=control-group` and `--collect`. The dynamic uid
  leaves no file; the unit's end is recorded as any request's.
- **Recorded limits:**
  - the program reports its own version, which the seal authenticates
    but cannot make true;
  - a reader that needs a home or a user prefix reads nothing here.
- **Unsupported readers** (anything outside this contract) keep the host
  outside the claim. Exploration and owner-trusted commands run as Pi's
  account.

#### Whether this is practical on stock Debian

On a **minimal stock Debian 13 server**, every check above passes:
- stock `sudoers` and `Defaults`, and the stock `sudo`, `su` and `common-*`
  PAM files;
- no polkitd;
- cron and units that run as root or as their own service accounts.

The claim then holds. **It does not hold**, and the host is recorded
*not separated*, where:
- **an enrolled user account has passwordless sudo**, common on personal
  servers (`alice ALL=(ALL) NOPASSWD: ALL`). Pi runs as that account for
  its user-level items, so it would be root. **This is an owner
  decision:** accept it (no separation there), remove the rule, or not
  enrol that account;
- **polkitd is installed** with rule files outside the reviewed list
  (desktop environments, `udisks2`, `NetworkManager`, `cockpit`);
- **PAM uses directory services** (`pam_sss`, `pam_ldap`);
- **sudo or PAM is customised** in any way the recogniser does not know.

Each of these is a reason shown on the host, never a silent pass. The
reviewed lists (PAM forms, polkit rule hashes) need upkeep with Debian
releases.

