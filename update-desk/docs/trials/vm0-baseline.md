# VM-0: the Debian 13 baseline capture (2026-11-16)

The read-only capture of the two baselines of the `debian13-stock` 1
profile (PLAN Task 28b Part 2, *VM-0*), and the synthetic fixtures made
from it for Batch 2. The capture ran on a disposable virtual machine;
each family's probes ran on a snapshot that was then rolled back. The raw
capture stays outside the repository. This record follows PLAN's rule for
`docs/trials/`: it gives no hostname, address, key, mirror or lab detail.
The account names below are PLAN's synthetic ones: the control account
`update-desk`, Pi `update-desk-pi` and the other account `alice`. The
cloud image's own default user is a stock account of that image.

## The baselines

- **`cloud`:** the Debian 13 generic cloud image, build 20261015, booted
  once with an unchanged cloud-init. Its published SHA512 matched (Debian
  does not sign cloud checksums).
- **`netinst`:** the Debian 13.7 netinst ISO, whose `SHA512SUMS.sign` has
  a good signature from the Debian CD signing key, installed with the
  standard and SSH server tasks and a root password, so without sudo. The
  `sudo` package was then installed as the documented prerequisite. Both
  states were captured; the fixtures are the state with sudo.

## Deviations from a pristine install

- **`cloud`:** cloud-init's first boot ran a `dist-upgrade` of 15 packages
  and a kernel (none of them a listed package), installed
  `qemu-guest-agent`, wrote a public apt mirror, and gave the image's
  default user sudo (group membership and a `NOPASSWD` drop-in).
- **`netinst`:** a serial console is configured in the installed system;
  the installer's late command added a test key to root's
  `authorized_keys`; one installer dialog (the CD as an apt source) was
  answered with its default; the installer added `qemu-guest-agent`.

None of these touches a fixture's file, except that the cloud image's
sudo drop-in is the image's own.

## Versions (both families unless noted)

| Package | Version |
|---|---|
| `openssh-server`, `-client`, `-sftp-server` | 1:10.0p1-7+deb13u4 (the binary reports `OpenSSH_10.0p2 Debian-7+deb13u4`) |
| `systemd`, `libsystemd0`, `libpam-systemd` | 257.13-1~deb13u1 |
| `libnss-systemd` | 257.13-1~deb13u1, `netinst` only |
| `polkitd`, `libpolkit-*` | 126-2, `cloud` only (no `pkexec`) |
| `sudo` | 1.9.16p2-3+deb13u2 |
| `libpam0g`, `libpam-modules`, `-modules-bin`, `-runtime` | 1.7.0-5 |
| `libpam-wtmpdb` | 0.73.0-3+deb13u1, `netinst` only |
| `dbus` | 1.16.2-2 |
| `dbus-user-session` | 1.16.2-2, `netinst` only |
| `cron` | 3.0pl1-197, `netinst` only |
| `at` | absent on both |

PLAN's family tables and *VM-0* notes record what the capture settled.

## The supplementary capture (2026-11-16)

A second read-only capture, after review P307's request, on snapshots of
the same baselines that were rolled back afterwards. The control account
was a synthetic `update-desk`; its masks were installed for the capture.
It recorded:
- `systemctl show` of the masked numeric and named control instances,
  after a reload: `LoadState=masked`, the mask as fragment,
  `UnitFileState=masked`, no drop-in, inactive and dead, no main process,
  control group or job, `NeedDaemonReload=no`; both refuse to start
  ("Unit … is masked");
- the escaped spelling `user@update\x2ddesk.service`: it loads from the
  template and is **not** masked by the two masks;
- the control account's own SSH session scope during a control login,
  logind's record of the session, and the scope's properties: logind writes
  `Wants=` and `After=` on `user@<control-uid>.service`, the same on both
  families but for the order of list properties;
- a grep of `User=` and `user@` across the twelve unit directories: every
  stock `User=` is a plain account name, except the template's `User=%i`
  and `capsule@.service`'s `User=c-%i`;
- the owning package (`dpkg -S`) of every fixture's source path; the files
  no dpkg list owns are written by their packages' maintainer scripts;
- Pi's group lines as `useradd --system --user-group` writes them: no
  member and, in `gshadow`, a locked password with no administrator.

## The fixtures (Batch 2 Part A, as reworked for review P307)

Under `crates/ud-root-proto/fixtures/debian13-stock/`, compiled in by
`ud_root_proto::fixtures`, and made by `scripts/gen-profile-fixtures.py`
from the capture directory (it reproduces them byte for byte, and records
each file's SHA-256 and its own in `MANIFEST.sha256`, which a test
checks). A
configuration file keeps its lines **byte for byte**, without only the
lines its consumer reads as blank or as a comment; a file outside the
canonical subset (printable ASCII, TAB and LF; no backslash continuation)
never matches. Exact lines are kept where the consumer's output is the
evidence: `sshd -T`, unit and session properties, logind's record, the
unit search path, listings and the polkit load report. Each file's `##`
header names its source, family, versions and, per file, the owning
package. `@PI@`, `@CONTROL@`, `@CONTROL_UID@`, `@CONTROL_HOME@`,
`@SESSION@` and `@SPELLING@` stand for the host's values. Trailing blanks
and TABs are captured bytes, so the directory's `.gitattributes` turns
whitespace checks off for it.

| File | Holds | Derived, not captured |
|---|---|---|
| `cloud/pam.txt`, `netinst/pam.txt` | the listings of `/etc/pam.d` and `/usr/lib/pam.d`; every file in them; the module configuration the stacks declare (`pam_env.conf`, `/etc/environment`, `limits.conf` and `limits.d`, `group.conf`, `login.defs`, `logind.conf` and `cloud`'s vendor `logind.conf.d` drop-in); the captured absences (`nologin`, `securetty`, SELinux, the motd, access and logind drop-in directories) | none |
| `cloud/nss.txt`, `netinst/nss.txt` | `nsswitch.conf`; the absent userdb record directories; `/run/systemd/userdb`'s one entry | none |
| `cloud/ssh.txt`, `netinst/ssh.txt` | `sshd_config`; `sshd -T` globally and for Pi with the product drop-in (the control account's and the other account's answers were byte-identical to the global one) | the installed drop-in listing (the directory was empty at capture) |
| `cloud/systemd.txt`, `netinst/systemd.txt` | the twelve-entry unit search path; `user@.service` and its three stock drop-ins; `capsule@.service`; the drop-in directories' listings and absences; the generator directories; the masked form (the escaped spelling's too, checked by the generator); the control session's scope, its properties and logind's record; every stock `User=` assignment | none |
| `common/stock-units.txt` | every stock unit file and link of the twelve directories, both families, per-boot content scrubbed: test input for the strict unit reader, judged by rule | not a fixture |
| `cloud/polkit.txt` | the rule directories in the build's order and their listings and absences; the two stock rules; the activation file, the bus policy and `polkit.service`; the unit's properties; the active bus owner's stable fields; the load report's message text | `/etc/polkit-1/rules.d` holding the product rule; the count "executing **3** rules" (captured: 2, the stock rules alone) |
| `netinst/polkit.txt` | the absence form: the stray `systemd-networkd.rules`, the unit not found, the absent activation file, bus policy and `/etc/polkit-1` | none |
| `common/product.txt` | the product's SSH drop-in for Pi, exactly the file VM-0 tested (both families), and its polkit denial rule | the polkit rule is the product's own form; Batch 3 installs both and E3 shows them in place |

**Not taken from the capture into fixtures:**
- Per-host or per-boot data: generated and transient unit names (mounts,
  consoles, sessions), PIDs, timestamps, host names in journal lines,
  device names and mount sizes.
- `/etc/default/locale`, which records the installer's locale choice. It
  is judged by rule instead: the captured link to `../locale.conf`, whose
  text holds only locale assignments.
- Account files. The tests use synthetic ones with the captured field
  forms (`*`, `!*`, `!`) and Pi's captured group lines.

## The second supplementary capture (2026-11-16)

A third read-only capture, on the same baselines (netinst with the sudo
prerequisite), before any mask:
- every link in the twelve unit directories and their subdirectories,
  with its target and whether it resolves: netinst 116, all resolving;
  cloud 130, all but one. The exception is cloud's netplan generator
  output, `multi-user.target.wants/systemd-networkd.service ->
  ../systemd-networkd.service` in `/run/systemd/generator`, whose target
  is not in that directory; the unit itself is in `/usr/lib/systemd/system`;
- the full stock unit tree of the twelve directories, this boot's
  generated and transient units included: cloud 258 files and 131 links,
  netinst 252 and 116, all root's;
- `capsule@.service`'s text (owned by systemd, the same on both);
- with all three masks installed, the escaped spelling's `systemctl show`:
  masked like the other two, its `Names=` printed quoted, an empty `User=`;
  a start fails "masked" with exit 1 and leaves no job.

The tree joins the repository as `common/stock-units.txt` (both families,
deduplicated), **test input judged by rule, never a fixture**: per-boot
content is scrubbed of host identifiers (partition UUIDs in names and text,
the interface name), and the capture login's own scope is rewritten as the
synthetic account alice's. `capsule@.service` becomes a fixture.

## The third supplementary capture (2026-11-16)

After review P308, on the same baselines:
- **Sessions, both families**, each opened by the control account during a
  check-like command, with the masks installed:
  - `a-desk-form-no-pty`: the desk's exact transport form (a remote
    command, `-T`, the desk's `env -i`); stdin not a terminal;
  - `b-no-pty-no-env-i`: the same without the environment reset;
  - `c-pty`: a forced PTY (`-tt`).

  logind recorded all three the same: `Type=tty`, `Class=user`,
  `Remote=yes`, `Service=sshd`, an empty `TTY=`. The scope text and its
  dependencies were identical but for ids and the order of list
  properties. What differed: the connection process's title (`@notty` or
  `@pts/0`), what `tty` reports, and `XDG_SESSION_ID`, which the desk's
  `env -i` removes. The ancestry: the probe's shell, `sh -c`, the
  connection's `sshd-session: <control>@notty` (the control UID), its root
  `[priv]` process (logind's leader), the listener, PID 1. The masked
  manager stayed masked, inactive and dead, with no job, through every
  connection and for 2 s after.
- **polkitd on cloud:** the running authority's credentials (UID, GID and
  groups all polkitd's), `polkit.service`'s `User=polkitd` with empty
  `Group=` and `SupplementaryGroups=` and `DynamicUser=no`, and its account
  lines: no member in `/etc/group`, a locked `gshadow` entry with no
  administrator or member, and no other group naming it.

The session fixtures now come from form a; polkitd's credentials become the
positive fixture of the launch rule. The generator derives the host
identifiers it must not write from the capture itself and holds none.

Nothing further is asked for.
