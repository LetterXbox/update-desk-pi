# Update Desk Pi

> **Archived (2026-12-07).** This project was retired in favor of a biweekly read-only scheduled audit run in a general-purpose coding-agent harness with interactive owner approval. See the [repository README](../.github/README.md) for the rationale and template.

Update Desk Pi is a self-hosted web page written in Rust that shows what software runs on your machines, whether a newer version exists, and how each piece updates. An optional Pi assistant discovers installed software read-only and returns record cards. Version checks and updates run as deterministic code without a model.

**What exists in v0.1.0.** Inventory tracking, deterministic version checks, owner sign-in and reverse-proxy authentication, Monitoring editors, a daily check schedule, GUI provider and API-key settings, read-only Pi discovery with deterministic checker-accepted record cards, SSH host enrollment, and the static root wrapper (`ud-root`) and account helper (`ud-xfer`). Running `serve` without `--updates` is monitor-only. Running `serve --updates` enables deterministic updates with post-update health checks and restore for three methods: a host's system packages row, individual apt items, and npm packages in an enrolled per-user account's own prefix.

**Tested for v0.1.0.** `cargo test --workspace --locked` passed (3,145 passed, 0 failed, 144 ignored), and the JavaScript tests pass. In live testing, the maintainer monitored one real Debian server with Docker Compose services from a desk VM and upgraded the desk across database schema migrations with settings unchanged. The maintainer also drove a disposable Debian test VM through the web UI to verify host key enrollment, AI discovery with an accepted card, an owner-clicked verified package update, a failing health check shown with **Restore** and **Re-check**, key rotation on re-adding a host, refusal of a stale install link, and detection of a different machine at the same address with automatic access reset.

**Not built yet.** The reboot and package-removal approval flow and the failure panel ([docs/PLAN.md](docs/PLAN.md), Task 29), Pi firefighting in owner-started incidents (Task 34), finishing Pi's separate shell account (Task 28b), token measurement (Task 30), retiring the earlier version-1 built-in updaters (Task 31), evidence retention (first v0.1.x item; [docs/RELEASE-CHECKLIST.md](docs/RELEASE-CHECKLIST.md)), and the automated acceptance test (Task 32).

## How it works

| Phase | Who runs it | Why |
|---|---|---|
| **Discovery:** find what is installed, how its version is read, and how it updates | Optional **Pi assistant** (read-only), checked by deterministic code | Package managers, hand-installed tools, and harness plugins vary across machines. You can also add records by hand or run the built-in listers. |
| **Version check:** compare installed versions with upstream releases | **Deterministic code**, no AI | Checks run often, must be reproducible, and must work with no model configured. |
| **Update:** back up, apply the update, and verify the result | **Deterministic code**, no AI (`serve --updates`) | Runs one of the supported built-in update methods (system packages, apt items, or enrolled-account npm), then verifies the version and health check independently. |
| **Firefighting** *(planned, Task 34)*: diagnose and repair a failed or broken update | Optional **Pi assistant**, started by you | Administrative access is granted only when you open an incident, scoped to that host and incident, logged, and revoked on close. |

Each tracked piece of software has a **record card**. A card records:

- what the software is and where it comes from;
- which host it runs on;
- how the desk reads its installed version;
- which upstream URL or API the desk fetches and what data it expects;
- how the software updates and, if declared, its health check;
- who supplied each part.

The version check reads only the machine-readable fields of a card.

## Safety model

The full safety contract is in [docs/REQUIREMENTS.md](docs/REQUIREMENTS.md).

- **A deterministic checker accepts record cards.** The checker validates card syntax, reads the installed version on the host, fetches the upstream source, and runs any declared health check before accepting a card. Model output never authorizes action.
- **Your click on Update is the sole authorization.** With `serve --updates`, the desk runs deterministic updates for three built-in methods whose parameters the checker validated: the host's system packages row (through the root wrapper), an individual apt item (through the root wrapper), and an npm package in an enrolled per-user account's own prefix (run as that account; root-owned npm prefixes are refused). Every other update method (`Pip`, `Brew`, `Container`, `SelfUpdate`, `Script`) and custom update commands are monitor-only with no **Update** control; the earlier version-1 updater paths are also refused. Without `--updates`, no update runs.
- **Root work goes only through an installed sudo allowlist.** Privileged actions run through a small static root wrapper (`ud-root`) and a sudoers allowlist that you install on each host as root. Rebooting a host or removing a package requires separate owner approval (flow planned in Task 29).
- **Pi receives administrative access only in an incident you start.** Discovery is read-only. Firefighting (planned in Task 34) grants access per incident and per host, with a time limit, full logging, and revocation when the incident closes.
- **Honest status and independent verification.** A failed, stale, or unparsable check shows *Can't verify*, never *up to date*. After an update, the desk reads the installed version and checks health itself instead of trusting installer output.
- **Explicit SSH trust.** The desk keeps its own `known_hosts`, requires you to enroll each host key after comparing its fingerprint, ignores your `ssh_config`, and refuses a changed key.
- **No private data ships, and assistant traffic has disclosed redirect limits.** The repository contains only synthetic examples, and nothing goes to any project-operated service. When you use the assistant, your messages and the data the assistant reads are sent to the configured model provider endpoint (a reply can take several requests). Enabled OpenAI modes are `openai-completions`, `openai-responses`, and built-in `openai`. Under pinned Pi `1.7.0`, a `307` or `308` redirect sends the conversation body directly to the redirect target's origin without the API key, so a redirecting endpoint can forward conversation content to another origin. Anthropic modes (`anthropic-messages`) are disabled because Pi `1.7.0` sends the API key to a redirect target. See [docs/PI-COMPATIBILITY.md](docs/PI-COMPATIBILITY.md).
- **Secret storage and same-user risk.** v0.1.0 links no OS keyring. Saved API keys are stored unencrypted in a private file under `<state>/secrets/` (directory mode `0700`, file mode `0600`, written atomically via a temporary file, with permissions checked on every read). Another process running as the same OS user can read the state directory and a child process's environment. Hostile code under the same UID is outside the threat model; run the desk under a dedicated OS account or in a container for stronger isolation.

The architecture is in [docs/DESIGN.md](docs/DESIGN.md), and tasks and review history are in [docs/PLAN.md](docs/PLAN.md).

## What it checks

- **Installed versions:**
  - npm global packages (`npm ls -g`);
  - Python packages read from installed metadata (`pip` never runs);
  - Debian packages (`dpkg-query`);
  - Homebrew formulae and casks read from Homebrew install records (`brew` never runs);
  - self-updating apps and vendor releases read from their state files and release links (the app never runs);
  - programs with a reviewed version command (`node --version`, `git --version`, and similar).

  Custom commands are refused as installed-version probes (in both the catalog runner and the card checker). An owner-approved `command` health check on an enrolled account's card runs as that account after you approve it on the card.
- **Pending OS updates on Debian-family hosts:** a simulated `apt-get -s upgrade` and the host's own list refresh, never `apt update`. The desk reports *No newer* only when the lists are known to be fresh.
- **Upstream versions:** the npm registry, PyPI, GitHub releases, and JSON endpoints.
- **Hosts:** the local machine and remote machines over SSH.

Reading files on a remote host, such as Homebrew records on macOS, requires staging the read helper first. Under **Monitoring**, open **Hosts** and click **Stage read helper**. Place the platform-suffixed helper binary (`helpers/ud-read-helper-<platform>` beside `update-desk`, or in `--helpers DIR`; see **Install layout** below). The desk writes it to `~/.cache/update-desk/helper/` on that host and checks its SHA-256 before every use.

## Build from source

Tested on a fresh Debian 13 machine as a regular user with `sudo`:

```sh
sudo apt-get update && sudo apt-get install -y build-essential git curl
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
. "$HOME/.cargo/env"
git clone https://github.com/LetterXbox/update-desk-pi.git
cd update-desk-pi/update-desk
cargo build --release --locked      # rust-toolchain.toml selects the Rust version
cargo test --workspace --locked     # optional
```

`cargo build --release --locked` produces both `target/release/update-desk` and `target/release/ud-read-helper`.

### Running tests

A test that cannot run in your environment fails instead of passing silently unless you skip it with `=1`:

- `UD_SKIP_ROOT_NS=1` skips root-namespace tests that need user namespaces;
- `UD_SKIP_BROWSER=1` skips browser tests that need `UD_PLAYWRIGHT_NODE` (a Node runtime with Playwright);
- `UD_SKIP_PYTHON=1` skips transport tests that need `/usr/bin/python3`;
- `UD_SKIP_SSH=1` skips transport tests that need `/usr/bin/ssh`;
- `UD_SKIP_XATTR=1` skips two root-namespace tests that need a filesystem with extended attributes;
- `UD_SKIP_NOEXEC=1` skips the real `noexec` mount test that needs a user and mount namespace allowed to bind-mount.

Only the value `1` skips a test. Every skipped test prints a `SKIPPED:` line. Tests for Linux-only code are reported as ignored on other operating systems.

Run `scripts/js-tests.sh` to execute the JavaScript and TypeScript extension tests (requires Node.js 22.18 or later; the Pi assistant itself requires Node.js 22.19.0 or later).

Run `scripts/release-check.sh` to build the two static helper programs below, with and without test hooks, and verify them. It needs only Cargo. Only exit status `0` together with the final line `release-check: ok` means the binaries at the printed paths passed their checks in that run. After a failure or interruption, do not ship the binaries at those paths. Hook builds use `target/ud-release-check-hooks/` as hygiene, not as a guarantee of isolation. The script assumes trusted build tools and no concurrent process modifying the source tree.

### Static root wrapper and account helper

Deterministic updates behind `serve --updates` (`--pi-updates` is accepted as an older alias) use two static binaries built separately:

```sh
cargo rustc --release --locked -p ud-root --bin ud-root -- -C target-feature=+crt-static
cargo rustc --release --locked -p ud-xfer --bin ud-xfer -- -C target-feature=+crt-static
```

Place `target/release/ud-root` and `target/release/ud-xfer` beside `update-desk`, or pass `--root-wrapper FILE` and `--account-helper FILE`. If a `FILE.sha256` file in `sha256sum` format sits beside either binary, its digest must match. The desk refuses builds compiled with test hooks.

The desk pins the helper releases it reads at startup and keeps trusting them if a later start omits the files. A host's installed wrapper runs root actions only when it matches that release, and a user-level item starts only when the host's installed account helper matches that release. Under **Monitoring**, open **Hosts**, follow **Root wrapper install…**, and click **Create install bundle** to generate the wrapper, the account helper, the sudoers rule, the host's request key, and one command to run on that host as root. The desk never installs them itself.

On an SSH host whose login names an identity file in host settings, the install command also creates a second account named `<account>-pi` with the desk's key and seals the desk's control account. The control account's home becomes root-owned with only the desk's key and a read-helper directory, its old home is moved aside rather than deleted, and its shell becomes `/bin/sh`. Stage the read helper again afterwards. Completing this account separation is tracked in Task 28b.

### Install layout

Staging the read helper and running Pi discovery require the helper binary and extension in the expected layout. Install them into `/opt/update-desk` with `sudo` (adjust the helper suffix if your target host is not `linux-x86_64`):

```sh
D=/opt/update-desk
sudo install -d -m 0755 "$D" "$D/helpers" "$D/pi-extension"
sudo install -m 0755 target/release/update-desk target/release/ud-root target/release/ud-xfer "$D/"
sudo install -m 0755 target/release/ud-read-helper "$D/helpers/ud-read-helper-linux-x86_64"
sudo install -m 0644 assistant/pi-extension/index.ts assistant/pi-extension/tools.ts assistant/pi-extension/package.json "$D/pi-extension/"
"$D/update-desk" serve --help
```

- **Read helper:** install `target/release/ud-read-helper` as a regular file (not a symlink) named `ud-read-helper-<platform>` inside `helpers/` beside `update-desk`, or pass `--helpers DIR`. Supported platform suffixes are `linux-x86_64`, `linux-aarch64`, `macos-x86_64`, and `macos-aarch64`. Each target host platform requires a helper built for that platform (for example, a macOS host needs a macOS build).
- **Pi extension:** install `index.ts`, `tools.ts`, and `package.json` from `assistant/pi-extension/` into `pi-extension/` beside `update-desk` (`index.ts` imports `./tools.ts`), or pass `--pi-extension PATH` pointing to `index.ts`. Without the extension, only connection tests launch. The desk finds `pi` via `--pi FILE` or `PATH`, and Node via `--node-dir DIR` or `PATH`.
- **Root wrapper and account helper:** place `ud-root` and `ud-xfer` beside `update-desk`, or pass `--root-wrapper FILE` and `--account-helper FILE`.

## Try it

```sh
# Optional: import a synthetic catalog of hosts and records (see examples/catalog)
/opt/update-desk/update-desk import-catalog examples/catalog

# Start the web page on http://127.0.0.1:7465 (add --updates to enable deterministic updates)
/opt/update-desk/update-desk serve
```

Open the printed address in your browser:

1. Under **Monitoring**, enroll your SSH hosts' keys.
2. Choose which records to monitor and save the scope.
3. Click **Run check now**.

The example catalog is synthetic; replace it with your own hosts and records.

State is stored in `~/.local/state/update-desk`, `$XDG_STATE_HOME/update-desk`, or the directory passed to `--state`. The desk creates a missing state directory mode `0700` owned by the user running it; if you pass a `--state` path under a root-owned directory, create it owned by that user first (for example, `sudo install -d -m 0700 -o "$(id -un)" -g "$(id -gn)" /var/lib/update-desk`). For `--bind`, `--origin`, `--tls-cert`, `--tls-key`, `--trusted-proxy`, and other options, run `/opt/update-desk/update-desk --help`.

### Password

The desk starts with no password by default. **Without a password, the desk is view-only:** anyone who can reach the page can view it, while updates, settings, the assistant and its API key, and record cards require a password (or the proxy sign-in below). The desk refuses requests sent to any host name other than its `--origin` or `--bind` address.

- **Turn on a password.** Open **Settings**, go to **Sign-in**, and click **Require a password**. Enter the one-time setup code printed at startup while no password is set:

  ```text
  No password is set, so the desk is for viewing only. To turn one on, enter this one-time setup code in Settings within 30 minutes: …
  ```

  Find the code in the terminal where you started the desk or in its service log. It expires after 30 minutes and works once; restart the desk to generate a new code. Nothing on the web page can set the first password without it. Enabling the password signs out every other browser immediately and keeps yours signed in. Sensitive actions such as key changes ask for the password again after 10 minutes.
- **Turn off the password.** Use the same **Sign-in** section in **Settings**. Turning it off requires the current password and returns the desk to view-only mode.
- **Reset a lost password.** Stop the desk and run `/opt/update-desk/update-desk auth reset` (with `--state DIR` if used) on the desk's machine. This removes the password, signs everyone out, and prints a new setup code on the next start.
- **Known limit on the desk's own machine.** Until Task 28b completes separate accounts, commands the assistant runs on the desk's own host run as the desk's user and can read its startup output, including a setup code.
- **Behind a single-sign-on reverse proxy.** In proxy mode (below), the proxy handles sign-in and the desk has no password of its own.

### On your LAN

To open the desk from other machines on your LAN, bind a LAN address. Plain HTTP works without a TLS certificate or reverse proxy:

```sh
/opt/update-desk/update-desk serve --bind 0.0.0.0:7465 --origin http://desk.example.lan:7465
```

Binding all interfaces requires `--origin`, set to the address browsers use. Turn on a password first. Without one, anyone on your LAN can view the desk and nobody can run updates. Over plain HTTP, the session cookie, password, and any API key you enter in **Settings** travel unencrypted on the LAN. For HTTPS or access from outside your LAN, pass `--tls-cert` and `--tls-key`, or place the desk behind a reverse proxy.

### OS package evidence on Debian hosts

An *OS packages* row reads apt's records and never runs `apt update`. To report *No newer*, the desk must verify that `/var/lib/apt/lists/partial` is empty. Because apt keeps that directory private, allow one sudo command for the account Update Desk uses on each Debian host, in its own sudoers file:

```sh
sudo visudo -f /etc/sudoers.d/update-desk-apt
```

Add this line, replacing `ACCOUNT`:

```text
ACCOUNT ALL=(root) NOPASSWD: /usr/bin/ls -1A /var/lib/apt/lists/partial
```

Keep this rule in a separate file from `/etc/sudoers.d/update-desk` (and use a file name without `.` or a trailing `~`, which `sudoers.d` skips). Installing or reinstalling a host's root-wrapper bundle replaces `/etc/sudoers.d/update-desk` with its single wrapper rule, which would overwrite any apt listing rule stored there.

Without this rule, OS rows still list pending updates they find, but show *Can't verify* when none are pending and name the missing command. OS rows also require a daily list refresh (the Debian default) and `APT::Update::Error-Mode "any";` in a root-owned file under `/etc/apt/apt.conf.d/` (for example, `printf 'APT::Update::Error-Mode "any";\n' | sudo tee /etc/apt/apt.conf.d/99update-desk >/dev/null`).

### Backups and moving the state directory

```sh
/opt/update-desk/update-desk state backup /path/to/backups/desk-2026-10-29.db
```

- Run the command while the desk is stopped. The target directory must already exist, belong to you, not be writable by group or others, and sit on a local filesystem (ext4, XFS, Btrfs, ZFS, or F2FS). Existing backup files are never overwritten.
- A backup refuses to start until adopted. After restoring a backup in place or to a new machine, run `/opt/update-desk/update-desk state adopt --restored`.
- After moving the state directory or restoring it by file copy or snapshot, run `/opt/update-desk/update-desk state adopt` before starting the desk. Without adoption, a restored database can show already-executed steps as pending.
- Adoption stops every unfinished batch and quarantines the resources it touched. Inspect those hosts, lift the quarantines in **Batches**, and run a fresh check before approving anything.
- Files named `.update-desk-backup-*.partial` are unfinished backups, not valid backups.

### Behind a single-sign-on reverse proxy

With `--auth proxy`, a reverse proxy you trust authenticates the owner. The desk listens on loopback and accepts requests only from `--trusted-proxy` (loopback by default) when both a boundary header with a shared secret and an identity header naming the owner are present:

```sh
/opt/update-desk/update-desk serve --bind 127.0.0.1:7465 --origin https://desk.example \
  --auth proxy --owner alice \
  --proxy-secret-file /path/to/secret --proxy-secret-header X-Example-Boundary
```

- The secret file must be a regular file you own, mode `0600`, holding 32 to 4096 printable characters with no spaces. The desk never prints it.
- The identity header defaults to `Remote-User` (override with `--identity-header`).
- The proxy must set both headers itself, replacing any client-supplied values, and must never pass client values through.
- If the proxy forwards the browser's `Origin` header unchanged, no further option is needed. If it rewrites the public origin to the desk's loopback origin, pass that loopback origin with `--expected-origin`; mutating requests then also require `Sec-Fetch-Site: same-origin`.
- The desk has no password in proxy mode. Proxy sign-in covers actions that would otherwise ask for recent password authentication, and **Settings** hides password controls.

All names and paths in the command above are synthetic examples.

## Known limitations

- **Unbounded evidence growth (release exception):** configurable evidence retention (DESIGN 3.2) is not implemented in v0.1.0, so `<state>/evidence/` grows without a bound while the desk runs checks. Adding a configurable age or size bound that preserves evidence referenced by open batches is the first v0.1.x item ([docs/RELEASE-CHECKLIST.md](docs/RELEASE-CHECKLIST.md)).
- **UI issues (none are safety issues):**
  - The discovery panel can show a session as Active after it ended, until reload.
  - After a host is removed and enrolled again, it reads *wrapper not installed* until its new install bundle runs.
  - The batch page's Installed column can show the old version after a finished update.
  - A healthy row shows no separate health status.

## Token use

Pi was chosen as a lightweight harness with short prompts. Planned token accounting ([docs/PLAN.md](docs/PLAN.md), Task 30; DESIGN 14.9) will record every provider request, including failed and interrupted ones, from the provider's usage report per discovery session, per accepted record card, and per update or firefight run. The automated acceptance test (Task 32) will publish a measured baseline with the model name, date, and token counts here. No baseline has been measured yet.

## How it is built

- **Server:** Rust with Axum for HTTP, Askama for server-rendered HTML, bundled SQLite for the catalog and append-only evidence, and plain JavaScript for page interactions.
- **Assistant (optional):** [Pi](https://pi.dev) (`@earendil-works/pi-coding-agent` `1.7.0`, MIT license) running on Node.js (`>=22.19.0`; gated on Node.js `v24.22.3`). You install both Pi and Node.js yourself; neither is redistributed in this repository. Pi `1.7.0`'s dependency tree is 120 packages under permissive licenses (full notices in [docs/RELEASE-CHECKLIST.md](docs/RELEASE-CHECKLIST.md)). Update Desk communicates over Pi's RPC interface through `assistant/pi-extension/`, which exposes only Update Desk's tools; third-party MCP servers and skills are disabled.
- **Pi version policy:** each Update Desk Pi release supports one pinned Pi version (`1.7.0` exactly, not `1.7.x`). Any other version reports *Pi version not validated* until the compatibility gate in `PLAN.md` Task 0 is re-run and recorded in [docs/PI-COMPATIBILITY.md](docs/PI-COMPATIBILITY.md), producing a new Update Desk Pi release.
- **Model provider and API key:** configured in the web page under **Settings**.

## Related projects

Self-hosted update dashboards already exist, including [linux-update-dashboard](https://github.com/TheDuffman85/linux-update-dashboard) and [PatchMon](https://github.com/PatchMon/PatchMon) for OS packages, and [What's Up Docker](https://github.com/getwud/wud) for containers, alongside AI-first server agents. Update Desk Pi combines optional AI-assisted discovery with deterministic version checks, deterministic owner-clicked updates, and independent post-update verification. See [docs/research/prior-art-20261025.md](docs/research/prior-art-20261025.md).

## License

Update Desk Pi's own code and documentation (Copyright (c) 2026 Update Desk Pi contributors) are dual-licensed under either of the following, at your option:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Third-party material in this repository (including captured Debian 13 test fixtures such as systemd unit files under LGPL-2.1-or-later and other packages) keeps its own licenses, and the MIT or Apache-2.0 choice does not apply to it. See [THIRD-PARTY.md](THIRD-PARTY.md) and [LICENSES/](LICENSES/) for full details.
