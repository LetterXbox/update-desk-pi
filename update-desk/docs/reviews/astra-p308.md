# GPT-6 Astra review P308: the answers to P307 (Part 2 Batch 2 Part A), changes required

- **Review:** GPT-6 Astra, round P308 (2026-11-16), in its own worktree,
  of `git show e3d300a`. That commit answers P307 and was written by
  Opus 5.5 through a helper session. Code read only; the manifest hashes
  and corpus counts were checked.
- **Verdict:** **changes required**; Part A is not accepted and Part B
  waits. P307-C1, C2, C3, C4, C6 and C7 are closed; C5's mode defect is
  fixed but its access guarantee is incomplete. The remaining derived
  forms are acceptable as provisional groundwork until E3.
  - **C1 (High):** gshadow-only membership is counted as a group polkitd
    runs with.
  - **C2 (Medium):** the session-scope exemption expects a terminal
    session, but the desk's probe connects without one.
  - **C3 (Low):** the generator's deny-list holds fragments of captured
    UUIDs.
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to `e3d300a`.

---

## Part 1 — Review text (P308)

> **P308 verdict: CHANGES REQUIRED.** P307-C1, C2, C3, C4, C6 and C7 are closed. C5’s original mode defect is fixed, but its access guarantee remains incomplete. The P290 §2 binding is narrowly structured, but rejects the desk’s normal SSH connection. **Part A is not accepted; Part B should wait.**
>
> The remaining derived listings, product polkit rule and “3 rules” report are acceptable as explicitly provisional groundwork until E3, with the gate closed and their installed behavior still requiring verification.
>
> 1. **P308-C1 — High: gshadow membership incorrectly grants polkitd runtime access.**  
>    `update-desk/crates/ud-root/src/separation/identity.rs:295`
>
>    **Failure scenario:** change polkitd’s primary GID to `65534`, retain `polkitd:x:988:` in `/etc/group`, and put `polkitd:!*::polkitd` only in `/etc/gshadow`. Leave the product rule directory root:polkitd `0750`. `groups_of()` unions group and gshadow membership, so `Creds.groups` contains GID 988 and the inactive-polkit check accepts directory access. Systemd’s `User=polkitd` initialization obtains supplementary groups through NSS; gshadow-only membership does not install that group. On activation, polkitd cannot enumerate the product directory, and its unconditional denial is absent.
>
>    **Suggested direction:** distinguish memberships an identity could acquire through `newgrp` from the actual credentials used to launch polkitd. Preserve the conservative union for Pi’s authority check, but require independently established runtime groups for positive access claims.
>
> 2. **P308-C2 — Medium: the scope exemption requires an interactive terminal session.**  
>    `update-desk/crates/ud-root/src/separation/systemd.rs:357`  
>    `update-desk/crates/ud-root-proto/fixtures/debian13-stock/cloud/systemd.txt:168`  
>    `update-desk/crates/ud-root-proto/fixtures/debian13-stock/netinst/systemd.txt:166`
>
>    **Failure scenario:** the desk invokes its root probe through its existing SSH command transport. That transport supplies a remote command without requesting a PTY (`update-desk/crates/ud-adapters/src/transport/ssh.rs:107`). Stock pam_systemd registers the connection without a terminal as `Type=unspecified`, ordinarily `Class=background`. Both fixtures instead require `Type=tty` and `Class=user`. Even with correct ancestry, scope, masks and dependencies, `bind_probe()` refuses the checking connection.
>
>    **Suggested direction:** capture and recognise the session produced by the actual probe transport on both families, retaining the existing ancestry, scope-property and dependency restrictions. Exercise that connection form in the positive tests.
>
> 3. **P308-C3 — Low: the generator retains capture-specific identifier fragments.**  
>    `update-desk/scripts/gen-profile-fixtures.py:494`
>
>    **Failure scenario:** the corpus sanitizer removes partition UUIDs from generated output, but its committed denylist embeds four capture-specific UUID prefixes. Publishing the generator therefore retains fragments of the identifiers being scrubbed.
>
>    **Suggested direction:** derive forbidden identifiers from the private capture during generation, or validate permitted synthetic identifier forms without embedding captured values.
>
> The new stock-unit corpus otherwise showed no private addresses, credentials or hostnames; its remaining nonzero UUID is systemd’s public EFI identifier. All 13 manifest hashes matched, and corpus counts matched the capture record. No edits, root or network operations occurred. The Rust suite was not rerun.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, as a Part A rework (Part B still waits). PLAN Task
28b Part 2, Batch 2's *As built (Part A, the P308 fixes)*, has the detail.
The gate stays shut.

- **C1:** one rule for every recogniser, two kinds of group facts:
  - *authority an identity could acquire*: the union of `/etc/group` and
    `gshadow` membership and `gshadow` administration over every name of
    its UID. Used only to refuse (Pi's groups; Part B's listed groups);
  - *credentials a service is launched with* (`Identities::launch`): as
    systemd forms them from `User=`, `Group=` and `SupplementaryGroups=`,
    with `initgroups` over `/etc/group` alone (the profile's NSS group
    source on both families). Used for positive access claims, never
    widened by `gshadow`.

  polkitd's access to the rules now uses its launch credentials, read from
  `polkit.service` itself. Your scenario (membership in `gshadow` only)
  refuses at `/etc/polkit-1/rules.d`; the same membership in `/etc/group`
  passes. The positive fixture is the third supplementary capture's cloud
  authority: `/proc` credentials `Uid: 988 988 988 988`,
  `Gid: 988 988 988 988`, `Groups: 988`, from `polkitd:x:988:988:…`,
  `polkitd:x:988:` and `User=polkitd`, `Group=`, `SupplementaryGroups=`,
  `DynamicUser=no` (synthetic text, as captured); the launch rule gives
  exactly that set (`polkitd_launch_credentials_match_its_captured_runtime_credentials`).
- **C2:** the capture contradicts the premise. Sessions opened on both
  families in the desk's exact transport form
  (`supp3-sessions/a-desk-form-no-pty.txt`: a remote command, `-T`, stdin
  not a terminal), without the environment reset
  (`b-no-pty-no-env-i.txt`) and with a forced PTY (`c-pty.txt`) were all
  recorded by logind as:

      Type=tty
      Class=user
      Remote=yes
      Service=sshd
      TTY=

  The scope text and dependencies were identical apart from ids and list
  order. So the `Type=tty`/`Class=user` form stays. The session fixtures now
  come from form a, the positive tests use its captured ancestry, and the
  binding judges nothing that differs between PTY and non-PTY (`TTY=`, the
  connection's `@notty`/`@pts` title, `XDG_SESSION_ID`, which the desk's
  `env -i` removes): it binds by the probe's own control group, logind's
  session record and the ancestry, as before. PTY and non-PTY sessions are
  not told apart, since logind does not tell them apart.
- **C3:** the generator now holds no captured value. It derives the
  identifiers it must not write from the capture trees at generation time
  (every UUID-shaped token but the public one, the network interfaces
  generators name, the guests' host names) and refuses a file holding one,
  and validates the permitted forms: every UUID-shaped token left is the
  zero form or systemd's public EFI vendor GUID. The interface is rewritten
  by pattern. The fixtures' Rust test checks the same permitted forms and
  names no captured fragment. A proof run with the UUID scrub, and then the
  interface scrub, disabled made the generator refuse each time without
  printing the value.
- **Mutation proofs:** 39, each killed by its test, every file restored by
  hash: the 34 earlier ones, and five for these findings.
- **The wrapper's bytes:** `7b2f9de0…` for this tree, the same on a second
  run.
