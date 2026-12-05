# Release checklist: v0.1.0

PLAN Task 23. This file records what was checked before the first public
release, and what was knowingly left open. Generated output (the
`cargo about` report, `cargo deny` logs) is not committed.

## Privacy audit (DESIGN 12)

- **What was audited:** everything that would be published, as a fresh,
  single-commit history prepared for release (owner decision), not a rewrite
  of the development history. That covers:
  - every file in the tree;
  - the history's content and commit metadata: the author and committer are
    the owner's GitHub noreply address, with no tags or notes;
  - project text with private provenance or account routing.
- **How:** a pattern scan over the tree and the history found no private
  value. Its pattern list (host names, addresses, VM IDs, private paths,
  account names and key material) stays outside this repository.
- **Independent review (Astra P427, then P428):** two kinds of private
  detail remained, and both were fixed:
  - **A captured identifier:** one file system serial in a captured Debian
    fixture. It is now masked, and the fixture generator and its test reject
    any real serial.
  - **Production-state prose:** descriptions of the owner's own servers and
    deployment in PLAN, REQUIREMENTS, the trial records and the reviews.
    - They are now generalized, and the technical points stay.
    - The stage-1 trial machines are described only as test machines, tied
      to no real server and with no host-specific configuration (P428).
    - The deployment and first-server entries keep only their dates and
      approvals.
- **Generated packages:**
  - **`cargo package --list`:** the crates are `publish = false`, and none
    is published to a registry. Each of the 13 crates' lists holds only files
    tracked in Git, besides the files Cargo generates, so the tree scan
    covers them.
  - **`npm pack --dry-run`:** the extension is `"private": true` and has no
    version, so npm refuses to pack it. Nothing is published to a registry;
    its files are the tree's, covered above.

## Licences

- **The project's own code and docs:**
  - `MIT OR Apache-2.0`: `LICENSE-MIT` (`Copyright (c) 2026 Update Desk Pi
    contributors`) and `LICENSE-APACHE`;
  - `license = "MIT OR Apache-2.0"` for every crate, through the workspace
    package;
  - `"license": "MIT OR Apache-2.0"` in the extension's `package.json`.
- **Material that is not the project's own** (captured Debian files, under
  their packages' licences): [THIRD-PARTY.md](../THIRD-PARTY.md), with the
  licence texts and Debian copyright files in [LICENSES/](../LICENSES/).
  - **Every record checked by script** (2026-12-05, on Debian 13): each of the
    fixtures' 274 unit records and 79 file records, against its owning
    package, that package's row in THIRD-PARTY.md, and its copyright file in
    `LICENSES/debian/`.
  - **How each owner was found:**
    - 320 by the package's file list;
    - 15 written by a generator (systemd's, or Netplan's through
      `libnetplan1`);
    - 14 written by a maintainer script from a package's template;
    - 4 that are empty or the project's own.
  - **Result:** all 353 map to 35 packages, and none lacks a row or a
    copyright file.
- **`cargo deny check licenses`** ([deny.toml](../deny.toml), all features):
  `licenses ok`, with no warnings (cargo-deny 0.22.3, 2026-12-05, on the release
  `Cargo.lock`).
- **`cargo about generate about.hbs`** ([about.toml](../about.toml)):
  succeeds with no warnings (cargo-about 0.9.3). Every crate resolves to an
  accepted licence: Apache-2.0 188, MIT 48, Unicode-3.0 19, ISC 4,
  BSD-3-Clause 3, CDLA-Permissive-2.0 1 and Zlib 1 (264 crates, one licence
  chosen for each from `about.toml`'s accepted list).
- **Cargo dependency licences**, by SPDX expression, from `cargo deny list`:

  | Licence | Crates |
  |---|---|
  | MIT | 224 |
  | Apache-2.0 | 184 |
  | Unicode-3.0 | 19 |
  | ISC | 7 |
  | Unlicense | 5 |
  | BSD-3-Clause | 3 |
  | Apache-2.0 WITH LLVM-exception | 3 |
  | MIT-0 | 2 |
  | BSD-2-Clause, BSL-1.0, CC0-1.0, CDLA-Permissive-2.0, Zlib | 1 each |
  | LGPL-2.1-or-later | 1 (`r-efi`, offered as `MIT OR Apache-2.0 OR LGPL-2.1-or-later`; the MIT or Apache-2.0 option applies) |

  Most crates offer a choice (`MIT OR Apache-2.0`), so a crate can count
  under more than one licence.

## Third-party notices: owner-installed, not redistributed

The desk launches Pi with Node.js. Both are installed by the owner, and
nothing from either is part of this repository or its builds.

| Component | Version | Licence |
|---|---|---|
| Node.js | `>=22.19.0` (Pi's `engines.node`; the gate ran on v24.22.3) | MIT, with bundled third-party components under their own licences |
| `@earendil-works/pi-coding-agent` (Pi) | 1.7.0 exactly ([PI-COMPATIBILITY.md](PI-COMPATIBILITY.md)) | MIT |

**Extension imports.** The extension in `assistant/pi-extension/` imports
these from the Pi installation it runs in. It bundles none of them, and has
no dependencies of its own:

| Package | Version in Pi 1.7.0 | Licence | Import |
|---|---|---|---|
| `@earendil-works/pi-coding-agent` | 1.7.0 | MIT | type only (`ExtensionAPI`) |
| `@earendil-works/pi-ai` | 1.7.0 | MIT | `Type`, re-exported from `typebox` |
| `typebox` | 1.3.27 | MIT | through `@earendil-works/pi-ai` |

**Pi 1.7.0's runtime dependencies.** These are its direct dependencies, as
`npm install @earendil-works/pi-coding-agent@1.7.0` resolves them:

| Package | Version | Licence |
|---|---|---|
| `@earendil-works/pi-agent-core`, `pi-ai`, `pi-codemode`, `pi-mcp`, `pi-tui` | 1.7.0 | MIT |
| `@silvia-odwyer/photon-node` | 0.3.4 | Apache-2.0 |
| `brace-expansion` | 5.0.12 | MIT |
| `chalk` | 6.0.0 | MIT |
| `cross-spawn` | 7.0.6 | MIT |
| `diff` | 8.0.4 | BSD-3-Clause |
| `highlight.js` | 10.7.3 | BSD-3-Clause |
| `hosted-git-info` | 9.0.3 | ISC |
| `ignore` | 7.0.8 | MIT |
| `jiti` | 2.7.0 | MIT |
| `lovely-mermaid` | 0.3.3 | Apache-2.0 |
| `minimatch` | 11.0.3 | BlueOak-1.0.0 |
| `proper-lockfile` | 4.1.2 | MIT |
| `quickjs-wasi` | 3.6.2 | MIT |
| `semver` | 7.8.5 | ISC |
| `typebox` | 1.3.27 | MIT |
| `undici` | 8.12.4 | MIT |
| `yaml` | 2.9.0 | ISC |

**Pi's full tree** (120 packages): 59 MIT, 37 Apache-2.0, 13 BSD-3-Clause,
6 ISC, 4 BlueOak-1.0.0 and 1 0BSD. All are permissive; none is copyleft.

## Release exception: evidence retention

- **Owner decision (2026-12-05):** v0.1.0 ships without evidence retention.
- **The gap:** DESIGN 3.2 promises configurable retention for raw output
  under `evidence/`, and nothing implements it. The folder grows without a
  bound for as long as the desk runs checks.
- **Known limitation:** the README must list it as one.
- **First v0.1.x item:** a configurable age or size bound that never
  removes evidence referenced by an open batch, with tests (PLAN Task 23).

## README build section, in a fresh Debian 13 container

Checked on 2026-12-05, following the README exactly as written.

- **Machine:** a fresh `debian:13` container (Debian 13 trixie).
- **User:** an unprivileged user, `tester` (uid 1000), with `sudo`. The only
  setup as root was installing `sudo` and creating that user; no compiler,
  `git` or `curl` was present.
- **Clone:** from a Git bundle of this release, standing in for the GitHub
  URL.

1. **Build from source:** `sudo apt-get install -y build-essential git curl`,
   rustup with `--default-toolchain none`, then
   `cargo build --release --locked`.
   - Both `update-desk` and `ud-read-helper` were built.
   - The toolchain was the one `rust-toolchain.toml` selects.
2. **Static root wrapper and account helper:** both of the README's
   `cargo rustc` commands built.
3. **Install layout:** the README's `sudo install` commands created the
   layout below, root-owned. `/opt/update-desk/update-desk serve --help`
   exited 0.

   ```text
   /opt/update-desk/update-desk, ud-root, ud-xfer             0755
   /opt/update-desk/helpers/ud-read-helper-linux-x86_64       0755
   /opt/update-desk/pi-extension/index.ts, tools.ts, package.json   0644
   ```

4. **Try it:**
   - **Catalog:** `import-catalog examples/catalog` saved the synthetic
     catalog (2 hosts, 6 records) to the default state directory.
   - **Fresh state directory:** the README's
     `sudo install -d -m 0700 -o "$(id -un)" -g "$(id -gn)" /var/lib/update-desk`
     created an empty directory, mode 0700, owned by `tester`.
   - **Serve:** `serve --state /var/lib/update-desk` listened on
     `http://127.0.0.1:7465` and answered `GET /` with 200 within 2 seconds.
     It printed the no-password setup-code line, and warned that Pi was not
     installed.
   - **Stop:** it stopped on SIGTERM, leaving its database and `evidence/`
     in that directory.
