# GPT-6 Astra review P264: the answer to P263 and the revised Task 28b Part 2 plan

- **Review:** GPT-6 Astra, round P264 (2026-11-15), in its own worktree,
  of `git show b98b334` (the fixes for P263-C1 to C3) and of the revised
  Part 2 plan in `astra-p263.md` Part 2, made by Opus 5.5 through a
  helper session. Code read only; the reviewer did not compile or run
  the tests.
- **Verdict:** **changes required.** P263-C2 and C3 are closed; P263-C1's
  retry case is fixed, but one medium code finding blocks accepting
  Part 1 as built. Seven plan findings (six high, one medium), including
  that D22's watch-only alternative is not yet sound as a full
  separation claim. Version selection and the output bound are accepted
  in principle. No private operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `b98b334`.

---

## Part 1 — Review text (P264)

> **CHANGES REQUIRED**
>
> Reviewed `b98b334` read-only. **P263-C2 and C3 are closed at code-review level:** the handler preserves the original status despite cleanup failure, and the short-write tests would fail under the old unchecked `put`. P263-C1's ordinary retry failure is fixed, but the directory-ordering issue below blocks accepting Part 1 as built. The deferred Part 2 work and VM stage are not themselves Part 1 findings.
>
> All references below are at `b98b334`.
>
> **Code findings**
>
> 1. **P264-C1 — Medium: creating directories invalidates the control-home preflight and can move the recovery record itself.**
>    References: `update-desk/crates/ud-root-proto/src/bundle.rs:726`, `update-desk/crates/ud-root-proto/src/bundle.rs:766`, `update-desk/crates/ud-root-proto/src/bundle.rs:819`.
>
>    A previously absent control home of `/var/lib/update-desk` passes preflight with `old=''`. The new directory loop then creates it. Consequently, `mv "$stage" "$chome"` puts the staging directory **inside** that directory instead of installing it as the home. The script clears `stage`, fails at the subsequent cache `chown`, and leaves that staging directory behind.
>
>    With an existing root-owned home containing the state directory, the home move instead takes `seal-archive` away from its canonical location. A subsequent containment failure therefore loses the recovery record that the next run expects.
>
>    **Required:** reject overlap between the control home and installation/state directories before mutation, or redesign the ordering to preserve those invariants. Add absent-home and existing-home overlap regressions.
>
>    For non-overlapping paths, the record's trusted parents, ownership, mode and pathname checks address ordinary forgery; a missing stale archive is handled, and successful rollback removes the record. Add explicit malformed-record and rollback/removal-failure tests to protect those branches.
>
> **Part 2 plan findings**
>
> 2. **P264-C2 — High: remote SSH sessions retain the same authentication-reuse problem cited for local sessions.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:170`.
>
>    `allow_any=auth_admin_keep` is accepted while remote sessions are allowed. On an otherwise accepted host permitting same-UID process attachment, Pi can inject into an enrolled account's existing SSH-session process and reuse that subject's cached authorization. The same route can reach that session's cached sudo authority. Checking `allow_any` does not prevent this.
>
>    **Required:** exclude reachable authenticated sessions, or enforce a process boundary that prevents Pi from taking over their subjects. Rejecting reusable polkit grants alone does not address sudo-session takeover. Add a remote-session cached-authorization fixture; the seat test is insufficient.
>
> 3. **P264-C3 — Medium: the PAM rejection wording contradicts the stock forms it promises to accept.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:153`.
>
>    Debian's stock `common-auth` uses a successful `pam_unix` jump past `pam_deny`, followed by `pam_permit`. Refusing every "`pam_permit`" and "success jump" rejects that stock stack, including through `polkit-1`.
>
>    **Required:** specify exact accepted control-flow forms, distinguishing the stock required sequence from authentication-bypassing changes. Include positive stock-file fixtures alongside the permissive-PAM negatives.
>
> 4. **P264-C4 — High: masking only the numeric user-manager instance leaves another control-account instance available.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:196`.
>
>    The accepted template uses `User=%i`, which accepts an account name too. Masking `user@990.service` does not mask `user@update-desk.service`. A root-owned unit can depend on the latter without containing any forbidden `User=` line, recreating the control account's manager through the accepted template.
>
>    **Required:** cover every supported instance spelling resolving to the control UID, including account-name aliases, and inspect effective activation references accordingly. Test a dependency on the named instance while the numeric instance is persistently masked.
>
> 5. **P264-C5 — High: `group:` plus the listed PAM stacks does not establish the login's supplementary groups.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:308`.
>
>    `group: files systemd` can coexist with an independent `initgroups: sss` rule. Also, `pam_group` in `sshd` can grant groups without appearing in the recognized `su`/sudo/polkit stacks. Pi could consequently hold `docker` or `disk` despite the static membership check passing. Existing processes can retain groups removed from the files.
>
>    **Required:** cover `initgroups`, actual login/session PAM paths, primary groups and retained process credentials—or establish the launched process's groups directly. Apply that effective identity to socket access and root-trusted-path checks, including named **group** ACLs. Add fixtures for these cases.
>
> 6. **P264-C6 — High: fixed socket names miss configured endpoints of the same privileged daemons.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:298`.
>
>    A rootful Docker daemon listening on an unauthenticated loopback TCP endpoint, or a differently named Unix socket, passes the listed pathname checks when `/run/docker.sock` is absent. Pi can still control the host through that endpoint.
>
>    **Required:** recognize the supported daemons' effective endpoint configurations and activation units; refuse unreviewed endpoints/authentication configurations. Otherwise, keep those hosts outside the separation claim. Test an alternate Unix endpoint and unauthenticated TCP endpoint.
>
> 7. **P264-C7 — High: the privileged-program scan excludes executable privilege on nonlocal filesystems.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:318`.
>
>    A mounted NFS filesystem without `nosuid` can expose a root-owned setuid program that Pi executes. Scanning only local filesystems leaves that route unexamined while the other checks pass.
>
>    **Required:** cover every reachable filesystem on which executable privilege is effective, or refuse unsupported mounts unless that privilege is disabled. The reviewed program manifest should also specify ownership, setid bits and exact permitted capabilities, not merely package identity and unchanged bytes.
>
> 8. **P264-C8 — High: D22's watch-only alternative does not yet preserve separation through shared executable inputs.**
>    Reference: `update-desk/docs/reviews/astra-p263.md:339`.
>
>    Suppose flagged account `alice` has passwordless sudo and periodically executes `/srv/team/job.sh`. An unflagged account running Pi can modify that group-writable script. Blocking Alice's own item commands, backups and restores does not stop Pi obtaining Alice's authority. The recorded shared-data limit therefore includes full privilege takeover.
>
>    **Required:** make admission identity-based, including shared-UID aliases, and establish that permitted accounts cannot modify executable/configuration/credential inputs trusted by flagged accounts. Also cover every execution route, queued/recovered work and privilege changes. Where that cannot be established, retain the whole-host refusal or explicitly present a weaker guarantee for the owner's decision.
>
>    **Assessment:** watch-only is a viable direction, but it is not sound as a full separation claim as currently described. D22 remains pending.
>
> The revised **version selection** addresses P263-C6 in principle: current checker step 2 rejects explicit paths, and binding execution to the selected path and opened descriptor avoids PATH substitution. The **bounded pipe capture and overflow refusal** address P263-C7's original output-file problem. Implementation must drain both streams concurrently, preserve a trusted result-writing boundary around the dynamic-user reader, and verify actual cgroup cleanup at the VM stage.
>
> I found **no private operational material in the diff**. No files were edited or committed; no builds or tests were run.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

### P264-C1 (Medium) — answered

Answered in the working tree on top of `97264e6`, for review. DESIGN 14.4
*Answer to review P264* has the detail.

- **Refused before any change.** The preflight now refuses a control home
  that is, contains, or lies inside any directory the install makes or
  writes in:
  - the wrapper's directory, `/etc/update-desk` and its `docker`
    directory;
  - `/var/lib/update-desk` and its `requests` and `debs` directories,
    which hold the archive record;
  - `/etc/sudoers.d`;
  - `/tmp`, where the inputs are staged.

  An existing Pi account's home is held to the same rule. This covers both
  cases in the finding:
  - an absent home of `/var/lib/update-desk` is refused, so the directory
    step never creates the home and the staging directory is never moved
    into it;
  - an existing home holding the state directory (`/var/lib`) is refused,
    so no seal can carry the record away.
- **Designer's call:** refusing rather than reordering. Under either order
  one of the two steps can move or fill the other. A dedicated account has
  no reason to live in these directories.
- **Tests** (root-ns):
  - `install_script_refuses_accounts_it_cannot_separate_changing_nothing`
    gains seven cases, each refused with nothing changed and no mutating
    tool run:
    - the absent-home overlap (`/var/lib/update-desk`);
    - the existing-home overlap (`/var/lib`);
    - a home inside `/etc/update-desk`;
    - a home in `/tmp`;
    - three malformed records: another path, a short stamp, and mode 0644;
  - `install_script_recovers_when_the_archive_record_cannot_be_removed`,
    with an `rm` that fails for the record:
    - **after a successful rollback**, the run refuses, the old home is
      back and the record is kept. The next run finds the archive it names
      gone, removes the record and seals;
    - **after the archive was made root's**, the run refuses with the
      record kept. The next run contains the same archive again,
      idempotently, removes the record and succeeds.

### P264-C2 to C8

Held for a structural review of the separation claim's bound; not revised
in this round.
