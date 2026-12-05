# VM stage A: monitoring and the proxy (2026-10-29 and 30)

The first acceptance stage of PLAN's owner-input work, run before
anything touches the owner's servers. It was run on a disposable Debian
13 virtual machine with synthetic data only. This record follows PLAN's
rule for `docs/trials/`: it gives no hostname, address, account, header
name, path or count from the owner's setup. Names below such as
`desk.example.test`, `demo-vm` or `udpi-other` are synthetic.

## Setup

- **The machine.** Debian 13 with 2 cores and 4 GB of memory. Its
  virtual disk ran with writeback cache, and its host stayed powered
  throughout. It was snapshotted before the stage, and again before the
  guest resets.
- **The builds.** The desk's release build. For two reset points, a test
  build with the test-only fault points (`--features test-faults`),
  which is never shipped. The release build was checked to contain none
  of the hooks.
- **The data.** A synthetic catalog. It had a local host and three SSH
  hosts: the machine over SSH to itself, a second account on it, and a
  Debian container inside it. Its records covered:
  - OS packages;
  - dpkg, pip and npm;
  - an npm package with a GitHub-tracked upstream;
  - synthetic Homebrew trees;
  - synthetic runtime-state and release-link apps.

## Results

| Area | Result |
|---|---|
| Proxy mode | **Passed.** nginx was the synthetic single-sign-on proxy, in both shapes: pass-through, and exact rewrite. It used basic-auth users for identity and a generated boundary secret that was never printed. Every request case of DESIGN 9.5 gave the designed status and refusal class. |
| SSH hosts | **Passed.** Three hosts were enrolled and identified: the machine itself, a second account and a container. |
| Read helper | **Passed.** It was staged over SSH, and the readings through it matched those in the desk's own process (15 readings). No synthetic app ever ran. A tampered helper was refused before it ran, and so was a loosened `.cache`. Staging under another account's folder was refused. |
| Real readers | **Passed.** dpkg gave installed, held, removed with configuration kept, failed configuration (`iF`), half-installed (`iHR`) and absent. pip, npm and a GitHub-tracked upstream also passed. |
| Ownership | **Passed.** Another account's database, side file, state ancestor and proxy secret file were each refused. |
| State directory | **Passed.** Renaming its parent while the desk ran did not redirect it. A restored backup, in place or moved, was refused until adopted. |
| Backup interrupted by a reset | **Passed.** In a loop of backups, every published name was a flagged copy. The interrupted backup stayed private, and the next backup reported it. |
| Backup before an update that ran | **Passed.** Each restore was refused until adopted. The old plan was refused, the evidence was historical until a new check, and npm's logs showed one installer run in all. |
| Reset during the update step | **Passed.** There was one dispatch, and no installer start in the recovery boot, through the 40-second window. The item needed a decision, and its resource was quarantined. |
| Reset after the dispatch commit | **Passed.** There were no installer starts, before the reset or in the recovery boot through the 40-second window. The item needed a decision, and the resource was quarantined. |
| Reset before the exit was recorded | **Passed.** There was 1 installer start before the reset, and no new one in the recovery boot, through the 40-second window. The item needed a decision, and the resource was quarantined. |
| APT, the periodic job | **Passed.** Every index was written before `update-stamp`. After the stamp, apt wrote only the `auxfiles/` mirror-list links, which DESIGN 3.7.3 now accepts under strict rules. |
| APT, a failing refresh | **Passed.** `update-stamp` stayed unchanged, and indexes were written with later change times and older modification times. The row read *Can't verify*; in that run the settings check answered first. |
| APT, success hooks | `APT::Update::Post-Invoke-Success` runs even after a failed `apt-get update`, so `update-success-stamp` stays unsupported. |
| APT, `partial/` | apt keeps it private and resets its mode on every run. **The owner chose one sudo rule.** Without the rule, the row reads *Can't verify* and names the command. With it, a desk on an account without other sudo rights reached *No newer*. Any other `ls` was still refused. |
| APT, *No newer* | Reached against real apt: first by a throwaway desk run as root, then by an unprivileged desk with the sudo rule. |

## How update runs were counted

A wrapper script around npm could not be used to count runs. The desk
refuses to update npm when npm does not run on the registry's node, and
the wrapper made it run on `/bin/sh`. That refusal is itself a safety
check working.

So the three reset points were run again, each on fresh state, with
Linux audit counting program starts outside the desk and npm.

- **The rule.** `-a always,exit -F arch=b64 -S execve,execveat -k
  ud-exec`, and the same for `arch=b32`. auditd wrote with
  `flush = SYNC`.
- **The run count.** The count is the desk's own start of the step,
  which the kernel records as `/usr/bin/env node /usr/local/bin/npm
  install --global <state>/artifacts/<tarball>`. npm's start of node is
  the same run, so it served as a consistency check, and so did npm's
  per-run debug logs.
- **Settled counts.** A record reaches the log a moment after the
  program starts. So each count first started a uniquely named sentinel
  program and waited for its record. auditd writes in order, so every
  earlier start was then in the log.
- **Each recovery boot.** Before the desk started, audit was enabled
  with both rules loaded and `lost 0`, and no kernel audit-loss message
  had appeared. The count was taken then. The desk's own start was then
  recorded in the same log. After 40 seconds, `lost` was still 0 and no
  loss message had appeared, and the count was taken again.
- **A positive control.** Next, the exact command shape was run against
  a missing `control-absent.tgz` with `--dry-run`. Each count rose by
  exactly one.

What this shows:
- **Records before a reset can be lost.** The two paused points were
  counted after `sync`. The during-step reset was triggered by a
  watcher, not a pause. In the reported run, the step's own start was
  lost, despite synchronous flushing; an earlier rerun kept it.
- **"No second run" rests on the recovery boot, through its 40-second
  window.** That is where a replay
  would happen, and there audit was shown to be loaded, loss-free and
  able to see the command. A count taken before a reset is supporting
  evidence only.

| Reset point | Before the reset | Recovery boot, before the desk | After the 40-second window | Control |
|---|---|---|---|---|
| After the dispatch commit | 0 | 0 | 0 | +1 |
| During the update step | lost | 0 | 0 | +1 |
| Before the exit was recorded | 1 | 1 | 1 | +1 |

## Fixed during the stage

Each fix has a test, and Astra reviewed it (records P104 to P112):
- "1 package update", in the singular;
- hints that name another account's ownership;
- distinct classes for a helper that fails its hash or sits under an
  untrusted folder;
- adopting a product backup is always recorded as a restore;
- an interrupted backup's side files are listed as leftovers;
- the `auxfiles/` rule;
- `partial/` read through the owner's sudo rule;
- the test-only pause hook.

## Left open

- **The lists reason as such.** The *lists changed after the last
  recorded refresh* reason was not shown on the machine, because a
  settings change answered first. It is unit-tested.
- **A wording nit.** After an adoption, a row reads *Not checked since
  the record changed*. *Since the state was adopted* would be clearer.
- **The owner's go-ahead.** Servers stage A needs it.
