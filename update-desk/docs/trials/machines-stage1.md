# Stage 1 on two representative test machines (2026-12-02)

PLAN Task 33's *Representative test machines*: the release build that passed
*VM acceptance* (commit `f9c09ad`) updated two disposable Debian 13 test
machines, **machine A** and **machine B**. This record follows PLAN's rule for
`docs/trials/`: it names no host, address, key, path, package list or service.

## Setup

- **Disposable machines.** Each machine ran on a private network and was
  deleted after its run.
- **Isolation.** A host-side fence allowed only the desk VM's SSH to the
  machine and the machine's requests to a package proxy on the desk VM.
  Inside each machine, the network managers were stopped and kept loaded with
  inert commands, so that its unit graph was unchanged; nothing was masked.
  Isolation and a live recheck were verified before any change.
- **Packages.** A reviewed GET-only proxy passed only the machine's configured
  repositories, by exact host and path. Where a repository could not be
  reached that way, the same signed index came from a mirror, and apt inside
  the machine verified the vendor's signature.
- **Something to update.** Before enrolment, a fixed list of each machine's
  packages was set back one version from its repositories, each file checked
  by digest. Each list included packages with running services, and shared
  libraries.
- **The desk** was the release build on the desk VM, rolled back to its
  snapshot before and after each run. The test scripts pressed Update,
  Restore and the related decisions on the test machines only, under the
  owner's approval of 2026-11-30.

## Results

| Leg | Machine A | Machine B |
|---|---|---|
| Daily pass after the set-back | every set-back package pending, nothing else | the same |
| Item update of a package with a running service | updated to its exact candidate, restart proved | the same |
| Restore from the row | the installed packages matched, the tracked unit ran, no monitored service was lost | the same |
| System update with an injected failure | failed on the stopped unit alone, every ticked package at its candidate, the packages left out unchanged | the same |
| The owner's Restore of it | restored and confirmed (the harness started the stopped unit first); the installed packages matched, no monitored service was lost | the same |
| Clean system update | every ticked package at its candidate, the planned restart proved | the same |
| Monitoring read and free space | read | read |
| A fresh daily pass after it all | nothing pending | nothing pending |

**Both machines at once,** from fresh machines:
- one scheduled pass read both;
- both item updates ran one after the other and were verified;
- machine A's system update was verified;
- machine A was stopped inside machine B's system update, which still ended
  updated and verified;
- the desk restarted during machine B's next update: the run was
  *uncertain*, followed to its end, the package verified with every other
  dpkg entry unchanged, then accepted.

The checks behind each verdict:
- **Restarts:** the product's recorded service answer and a changed systemd
  invocation id.
- **Nothing else changed:** in the update legs, the whole dpkg status
  database before and after, by architecture. The Restore comparison is
  narrower: it leaves out residual configuration entries and architecture
  qualifiers, and allows transient units to change (deferred until before
  unattended use).

## Limits

- **Not every package was exercised.** Some of machine B's packages were not
  set back, so their updates were not exercised.
- **Isolation** keeps the network managers inert, with no DHCP and no
  routes, and apt retries more than on a connected host.
- **Before a production host:** the owner's approval, and the gates PLAN
  lists.

## Harness

The test scripts and their review records live outside this repository. Their
last versions were cleared by GPT-6.2 Astra before each run, with two issues
judged not critical by the resolver and deferred until before unattended use.
Earlier runs on these machines found one product defect (fixed before this
build) and a series of harness and isolation faults, each fixed and reviewed
before the next fresh machine.
