# GPT-6 Astra review P260: PLAN Task 28b Part 1, Pi's account and the sealed control account

- **Review:** GPT-6 Astra, round P260 (2026-11-15), in its own worktree,
  of `git show 607cb9d`, made by Opus 5.5 through a helper session. Code
  read only; the reviewer did not compile or run the tests.
- **Verdict:** **changes required**, with two high findings and one
  medium, and notes on what Part 2 must add. No private operational
  material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
`607cb9d`.

---

## Part 1 — Review text (P260)

> **CHANGES REQUIRED**
>
> Reviewed `607cb9d` as Part 1 only. The deferred command move and P229 closure are not themselves findings.
>
> 1. **P260-C1 — High: a stale `.pub` can replace the control account’s usable key and lock out the desk.**
>    `update-desk/crates/ud-adapters/src/capability.rs:530` reads `<identity>.pub` and compares its fingerprint with `login_key_id()`, which reads that same file. This establishes no relationship to the private key. After a key rotation leaves a stale `.pub`, bundle creation can still proceed from the existing enrolment; `update-desk/crates/ud-root-proto/src/bundle.rs:653` installs the stale key as the control account’s **only** authorized key. The later hash comparison merely confirms installation of those same wrong bytes. Documenting this limitation does not make the destructive key replacement safe. Establish possession of the matching private key before offering a sealing bundle, and refuse mismatches before changing the host.
>
> 2. **P260-C2 — High: sealing can recursively delete an unrelated directory.**
>    `update-desk/crates/ud-root-proto/src/bundle.rs:539` accepts any existing `<home>.ud-new` that is a real directory. `update-desk/crates/ud-root-proto/src/bundle.rs:651` then deletes it recursively. For example, another account’s home or retained owner data at `/home/update-desk.ud-new` passes this preflight and is deleted during the first seal. There is no provenance, ownership, emptiness or account-home check establishing that it is disposable staging. Refuse existing destinations or create a fresh exclusive staging directory; never infer disposability from this suffix.
>
> 3. **P260-C3 — Medium: predictable account failures occur after installation has changed the host.**
>    The existing-Pi-account checks at `update-desk/crates/ud-root-proto/src/bundle.rs:542` check its uid and unequal home, but not whether its home supports key installation. An existing Pi account with a missing home under root-owned `/home`, or an unwritable `.ssh`, passes. The script replaces the wrapper, helper, configuration and sudoers before `update-desk/crates/ud-root-proto/src/bundle.rs:641` predictably refuses. Likewise, the old-home destination collision is checked only at line 658, after mutations. Move determinable refusals into preflight and provide rollback or explicit recoverable transaction boundaries for subsequent failures. The claim that a refusal changes nothing is currently false.
>
> Non-blocking notes and requirements for Part 2:
>
> - **The cache exception needs a clean transition from the old control uid.** Root deliberately stops at `.cache/update-desk` (`update-desk/crates/ud-root/src/accounts.rs:353`). Distinct unprivileged uids cannot ordinarily traverse its `0700` boundary. However, a Pi-controlled process already running as control survives the home rename and can write the new cache. It can replace the helper between its separate hash check and execution (`update-desk/crates/ud-adapters/src/helper.rs:412`); root’s layout check still passes. Part 2 must eliminate surviving execution and persistence as control, rebuild trusted helper state, and prevent further Pi-selected execution under that uid. Moving `ud_host_run` alone is insufficient.
>
> - **Refuse effective routes back to control.** Before asserting separation, Part 2 must reject a usable control password, including an empty password, and effective sudo/PAM/polkit permissions allowing Pi or an enrolled user account to become control or launch `systemd-run --uid=control`. Merely having `su` or `systemd-run` installed is not such a route. Existing control cron/`at` jobs, lingering user services, transient units and processes must be checked or retired where they can continue Pi-chosen code. Locking the password alone does not remove those routes.
>
> - **The parts split is workable, but closure must remain conditional.** `update-desk/docs/PLAN.md:9583` permits control-login calls to be “listed as not established.” Such a listing cannot coexist with claiming the boundary or P229 closure for a host where those calls still execute Pi-controlled code. Exploration, trusted commands and executable version readers must move, be refused, or keep that host outside the separation claim. Part 3 can remain separate while local hosts remain outside that claim.
>
> - **The record’s evidence path looks sound within its limited meaning.** The accounts result is inside the authenticated, request-bound reply; wrapper trust, account names and exact authorized-key bytes are checked before recording separation. Older revision content remains compatible, and wrapper-trust withdrawal clears separation. I found no independent record-forgery route or private operational material in the change.
>
> - **Validation remains incomplete by design.** The account-management tests use stubs. Real SSH acceptance, interrupted installation, lingering-state migration and SELinux labeling still need validation before deployment; the documented SELinux lockout possibility needs handling or preflight refusal.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

All three findings are answered in the working tree on top of `8a68c8a`,
for review. DESIGN 14.4 *Answer to review P260* has the detail; PLAN Task
28b has the entry.

### P260-C1 (High): a stale `.pub` — answered

- A sealing bundle now needs the public key to be the one the private key
  file states. The desk reads OpenSSH's own private key format
  (`openssh-key-v1`), whose public key blob is stored unencrypted ahead of
  the private part (`ud_adapters::capability::private_key_public_blob`).
- It reads the file through the login's existing descriptor checks, at
  most 64 KiB. It uses the public blob only, reads nothing of the private
  part, and zeroizes what it decoded.
- A mismatch, more than one key, or another format (PEM, for example)
  gives no seal, with the reason. The check sits where the seal is
  decided, so:
  - the install page offers no sealing bundle, and the script it offers
    carries `seal='no'`;
  - the probe records no separation.

  Nothing on the host changes.
- **Designer's call.** `ssh-keygen -y` would add a program on the desk's
  side and needs a passphrase for an encrypted key. An authenticated login
  leans on how `ssh` pairs a `.pub` with its private key. The format's own
  public blob needs neither.
- **Not established:** that the private part itself is valid. Enrolment
  and every probe log in with that identity, so a damaged key fails there
  first.
- **Tests:** `capability::tests::the_sealed_key_is_the_private_keys_own`
  covers no private key, a match, a new key beside the old `.pub`, two
  keys, PEM and a missing end line. `ud-web`'s
  `recheck_records_pis_account_once_the_wrapper_finds_the_accounts_separated`
  covers the page, the script and the record with a matching key, and with
  a new key beside the old `.pub`.

### P260-C2 (High): the seal could delete a directory it did not make — answered

- The sealed home is built in a directory this run creates exclusively:
  `mktemp -d` beside the home, named `.ud-seal.XXXXXXXX`.
- No directory the script finds is staged in or removed. The only
  recursive removal left is of that staging directory, by the path
  `mktemp` returned, on a failure.
- `<home>.ud-new` is no longer used.
- **Test:** root-ns
  `install_script_never_removes_a_directory_it_did_not_create`. Owner data
  at `<home>.ud-new` survives the seal, and no staging directory is left.

### P260-C3 (Medium): refusals after changes — answered

- **Into the checks**, before anything changes:
  - the old home's new name, computed once, must be free;
  - an existing Pi account's home must take the key, as Pi's account
    judges it. The test runs through `runuser` and writes nothing: a
    directory it can write and enter, a `.ssh` that is likewise if there,
    and no directory at `.ssh/authorized_keys`;
  - for a Pi account still to be made, neither `/home/<pi>` nor a group of
    its name may exist;
  - `mktemp` must be present.
- **Order (designer's call):** the account steps run first, before the
  wrapper, helper, configuration and sudoers rule. The accounts file
  follows the sudoers rule, once its directory exists.
- **Recoverable boundaries.** Each completed step is recorded. A tool that
  fails afterwards (`useradd`, `runuser`, `mv`, `chown`, `usermod`,
  `visudo`, `loginctl`, `apt-get`) stops the script, which then:
  - names the steps done, which are kept, nothing undone;
  - removes only its own staging directory;
  - says to fix the cause and run the command again, which completes the
    rest, since every step is idempotent.
- **One rollback:** a failed swap of the homes puts the old home back. If
  that also fails, the message names where the old home is.
- **The claim now reads:** a refusal from the checks changes nothing, and
  a later failure changes only the steps it names. This is stated in the
  script's header, the bundle's module text and DESIGN.
- **Tests:** root-ns
  - `install_script_names_the_steps_it_kept_when_a_tool_fails`: a failing
    `usermod`; the steps named; the wrapper and the sudoers rule not yet
    touched; no staging left; then the command run again completes;
  - five new cases in
    `install_script_refuses_accounts_it_cannot_separate_changing_nothing`:
    Pi's account without its home, a file at its `.ssh`, something at its
    new home, a group of its name, and the old home's new name taken.
    Each changes nothing and runs no mutating tool.

### The non-blocking notes: how Part 2 takes them (planned, not built)

*Superseded on 2026-11-16 by PLAN Task 28b Part 2, written to the
contract of reviews P288 and P290. That plan's* Kept *and* Removed *lists
trace each item below. This text is kept as the record of what was
reviewed.*

The coordinator recorded these as requirements. No owner decision is
needed. **Separation stays a per-host claim.** A host that fails any item
below is recorded *not separated*, with the reason. Its system items are
then monitor only, and neither 14.4's boundary nor the P229 closure is
claimed for it.

1. **The cache exception and surviving control processes.**
   - The install retires everything still running as the control uid:
     - it turns off its lingering, since the control account no longer
       runs account commands;
     - it stops its user manager (`user@<uid>.service`);
     - it ends its other sessions and processes.
   - On every install, the install empties `.cache/update-desk` and
     builds it again.
   - The desk forgets the host's staged read helper when a separation is
     first recorded, so it is staged again.
   - Root's check adds a breach for any process of the control uid
     outside the probe's own session (the `sshd` session, the shell and
     `sudo` that run the wrapper). **Designer's call, to be reviewed:** a
     probe that meets another of the desk's own logins at that moment
     records no separation, and says to re-check.
2. **Routes back to the control account.** Root's check adds:
   - **the password.** The `/etc/shadow` field must be unusable: `*`, or
     locked with `!`. An empty field is refused. The install sets `*`
     (designer's call: `!` locks key logins too where `sshd` runs without
     PAM).
   - **sudo.** For Pi's account and each enrolled user account, `sudo -l
     -U <account>` is read as root (a new fixed executable). Refused:
     - Pi's account with any rule at all;
     - a user account with a rule that runs, without a password, as the
       control account or as `ALL`;
     - a user account whose password rules sit under defaults that share a
       cached credential across terminals (`timestamp_type=global`,
       `!tty_tickets`).

     Password rules otherwise stay allowed. **Designer's call:** refusing
     every `sudo`-group member would leave almost no host separable.
   - **PAM.** The `auth` stacks of `/etc/pam.d/su` and `su-l`, includes
     followed, must not let a module grant success before `pam_unix`
     (`pam_wheel trust`, `pam_succeed_if`, a `sufficient` `pam_permit`).
     Anything it cannot read is refused.
   - **polkit.** A local rule or `.pkla` that grants
     `org.freedesktop.systemd1.manage-units`, `org.freedesktop.machine1.*`
     or `run0`'s actions without authentication keeps the host outside
     the claim. Shipped defaults ask for an administrator, which an agent
     without a terminal cannot answer. **Designer's call:** a textual
     check of the rule files, refusing what it cannot read; a JavaScript
     rule is not evaluated.
   - `su` or `systemd-run` merely being installed is not a route.
3. **Scheduled and persistent work as control.**
   - The install retires the control account's crontab and its `at`
     jobs. It moves them into the kept old home, which is root's, and
     does not run them.
   - Root's check refuses any that remain: the crontab file under
     `/var/spool/cron`, `atjobs` entries of the control uid, and loaded
     transient or service units whose `User=` is the control account.
4. **Calls through the control login whose command Pi or Pi's card
   chose:**
   - **exploration** and **owner-trusted commands** run as Pi's account;
   - **a system item's executable version reader** runs as a new
     read-only wrapper verb. Its unit has `DynamicUser=yes`,
     `ProtectHome=yes`, `NoNewPrivileges=yes`, a read-only file system
     and no network. Neither Pi's account nor the control account can
     reach it, and its output comes back sealed.
   - **Designer's call:** if that verb is rejected in review, a host with
     a system item read this way stays outside the claim.
5. **The move itself.**
   - `ud_host_run` for a system item goes to Pi's login. The click
     snapshot holds Pi's account from the enrolment revision it was made
     under, and admission checks the login and its key id against it.
   - A new step-7 sub-check makes a system item monitor only on a host
     that is not separated, with the reason.
   - Tests: `pi_commands_never_run_as_the_control_account`, root-ns cases
     for each new breach, the retirement steps, and a desk test that a
     host failing any item claims nothing.
6. **Validation still owed** (P260's last note): real SSH acceptance, an
   interrupted install, the move of lingering state, and SELinux labels.
   For SELinux, Part 2 adds a check before any change. When SELinux is
   enforcing, the script runs `restorecon` on the new home if it is
   present, and refuses otherwise.
