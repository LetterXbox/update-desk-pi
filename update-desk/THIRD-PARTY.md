# Licences and third-party material

Update Desk Pi's own code and documentation are licensed under either of
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

The paths below hold material that is not the project's own. That material
keeps its own licence, and the MIT or Apache-2.0 choice does not apply to it.

## Captured Debian 13 files: `crates/ud-root-proto/fixtures/debian13-stock/`

These test fixtures hold stock files captured from Debian 13 installations:
unit files, PAM, NSS, SSH and polkit configuration, and directory listings.
Each file is under the licence of the Debian package that ships it. The `##`
header lines, `MANIFEST.sha256` and the record markers (`### …`) are the
project's own.

Most of `common/stock-units.txt` is systemd's unit files, under
**LGPL-2.1-or-later**. Each of those files carries its own
`SPDX-License-Identifier` line, and the licence text is in
[LICENSES/LGPL-2.1.txt](LICENSES/LGPL-2.1.txt).

The units under `/run` were written at boot by generators:
- **systemd's generators** (`systemd-fstab-generator`,
  `systemd-ssh-generator`) and the systemd manager: under systemd's licence.
- **Netplan** (`netplan-generator`, through `libnetplan1`): three files
  (`netplan.stamp`, `netplan-ovs-cleanup.service` and
  `systemd-networkd-wait-online.service.d/10-netplan.conf`), whose fixed text
  comes from `libnetplan1`. They are under **GPL-3.0**, Netplan's licence;
  the text is in [LICENSES/GPL-3.txt](LICENSES/GPL-3.txt).

Some configuration files are owned by no package, because a package's
maintainer script writes them from a template:
- `/etc/nsswitch.conf`: `libc-bin`'s template, with the `hosts` line extended
  by `libnss-myhostname` and `libnss-resolve`;
- `/etc/pam.d/common-*`: `pam-auth-update` from `libpam-runtime`, with
  `libpam-runtime`'s templates and `libpam-systemd`'s profile;
- `/etc/ssh/sshd_config`: `openssh-server`'s template.

`/etc/environment` is captured empty. The Update Desk Pi drop-ins named in
the fixtures (`90-update-desk.conf`, `00-update-desk-pi.rules`) are the
project's own.

Every package that contributes files is listed below. Its licence is
taken from the `Files: *` entry of each package's Debian copyright file.
The full copyright files, as Debian 13 ships them, are in
[LICENSES/debian/](LICENSES/debian/), and the GPL and LGPL texts they refer
to are in [LICENSES/](LICENSES/).

| Package | Licence |
|---|---|
| `systemd`, `udev`, `systemd-timesyncd`, `systemd-resolved`, `libpam-systemd`, `libnss-myhostname`, `libnss-resolve` | LGPL-2.1-or-later |
| `libnetplan1`, `netplan-generator` | GPL-3.0 |
| `libc-bin` | LGPL-2.1-or-later |
| `polkitd` | LGPL-2.0-or-later and Expat |
| `cloud-init` | GPL-3.0 or Apache-2.0 |
| `openssh-server` | the OpenSSH licence (BSD-style) |
| `apt`, `apt-listchanges`, `dpkg`, `ifupdown`, `login`, `man-db`, `unattended-upgrades`, `util-linux`, `uuid-runtime`, `apparmor` | GPL-2.0-or-later |
| `e2fsprogs`, `logrotate`, `nftables`, `qemu-guest-agent` | GPL-2.0 |
| `grub-common` | GPL-3.0-or-later |
| `dbus`, `dbus-system-bus-common` | GPL-2.0-or-later or AFL-2.1, with parts under Expat and a Tcl BSD-style licence |
| `libpam-modules`, `libpam-modules-bin`, `libpam-runtime` | BSD-3-Clause or GPL |
| `passwd`, `login.defs` | BSD-3-Clause |
| `sudo` | ISC |
| `cron` | Paul Vixie's licence |
| `wtmpdb` | BSD-2-Clause |

## Captured command output: `crates/ud-root/fixtures/`

`closure-*.txt` hold `systemctl show` output from disposable test machines,
with the device and disk identifiers replaced by synthetic ones. They hold
property values, not file text from any package.

## Not redistributed

Node.js, Pi and their dependencies are installed by the owner and are not
part of this repository. The Pi extension in `assistant/pi-extension/`
imports Pi's packages at run time and bundles none of them. Their names,
versions and licences are listed in
[docs/RELEASE-CHECKLIST.md](docs/RELEASE-CHECKLIST.md).
