# Stage 1 acceptance on two VMs, one build (2026-12-01)

This is DESIGN 15.5's cases A1 to A21, and A40 and C1, for PLAN Task 33's
*VM acceptance*, run in full on one build after PLAN's *P362 follow-ups* and
*P363 follow-ups* (the kept archive's architecture through backup, dispatch
and Restore, the restart judgment's typed answer, template units, and the
comparison of co-installed instances). It keeps every case and leg of the run
before, on `93ba5f0`'s build: the C leg, the B leg, the chunked B leg, the
closing-inventory leg, the trigger legs with real packages, the C library and
systemd, the stuck host, the wrong-architecture cache, the generated
drop-ins, the restart refused before the update, a trigger recipient whose
script fails, the realistic set on the unmodified cloud image, and ordinary
Debian services on two images. It adds the kept archive's architecture at
Restore, and the services whose packages ship a template unit, which were
monitor only before. Every case below ran on that build. The one result taken
from an earlier build is A12's drain, marked **Inherited** where it appears;
the stuck host starts on an earlier build on purpose.

The run used two disposable Debian 13 virtual machines and synthetic data
only. Each session rolled both machines back to their snapshots before it
started and again after it ended, and both were stopped at the end. This
record follows PLAN's rule for `docs/trials/`: it gives no hostname,
address, key, path or count from the owner's setup. The account names are
synthetic: the control account `update-desk`, Pi's account name
`update-desk-pi`, and the per-user accounts `udpi-npm` and `udpi-svc`.

## The build

- **One staged binary set, from commit `f9c09ad`** (the code of the P363
  follow-ups). It was built on the build VM from one checkout, in separate
  invocations:
  - `update-desk`, built alone in release mode;
  - `ud-root` and `ud-xfer`, the release check's plain release builds;
    the release check passed on the same commit;
  - `ud-read-helper`, built alone in release mode from the same commit.
- **Their SHA-256,** confirmed before the first session:
  - `update-desk`
    `86cfc0ef87054aaac104fd44fc9be2d88715ab04f6e2c1353f707b6711a85a4c`
  - `ud-root`
    `bc8d7a9d5c59d9f8f048e739184a49cb5c0272edeb51a99a2ff2762686cc8236`
  - `ud-xfer`
    `7eeaf9b173fc962032839a37cbea5f2860c915d6157e43adbbc19ab638497767`
  - `ud-read-helper`
    `fc69d17cfb175be035b53bf7d3df2d93c40a7b489963d742889d640893b58332`
- **All four are fresh builds.** `update-desk`, `ud-root` and, through the
  protocol crate, `ud-xfer` differ from `93ba5f0`'s; `ud-read-helper` has the
  same bytes.
- **Thirty-eight sessions recorded all four staged binary hashes.** The
  stuck-host session began on the earlier build. After the switch it
  identified the new desk and current wrapper and reported the matching
  read-helper digest. Its only recorded `ud-xfer` hash is the earlier
  build's. The desk staged the build's read helper for the account it
  enrolled.

## Setup

- **Desk VM and target VM.** The desk runs on the desk VM and manages the
  target VM over SSH; their machine ids differ. Every case ran this way
  except A17, which needs the desk's own machine, and the services on the
  plain installer image, where the desk VM managed itself over SSH.
- **The images.** The target VM is Debian 13's cloud image, whose network
  netplan sets up; the desk VM is a plain installation.
- **The apt cases and C1** use a local signed apt repository of synthetic
  packages on the target VM, each case in its own session, with the
  host's Debian sources removed before the system-package cases. The
  harness ran each case script as root on the target VM. It reached the
  desk's page through an SSH tunnel to the desk VM, and read the desk's
  database there over SSH. The desk reached the target only through its
  own logins.
- **The legs with real packages** ran on the same two VMs. The target's own
  Debian source was replaced by Debian's `trixie`, `trixie-updates` and
  `trixie-security` from a public mirror, signed by Debian's archive keyring
  (named by its file, not its link), and, for the realistic set and the
  services on the cloud image, Docker's repository from a public mirror, signed by Docker's key. Packages were put
  one version back from those sources, or from Debian's own archive of
  earlier packages where the sources hold one version. The target image has
  `man-db` installed. After each request the harness printed what the
  wrapper's output says of triggers and what dpkg recorded at apt's
  checkpoint.
- **Login counts.** Every login the account and A40 sessions count is
  printed with its own journal time, next to its window's start and end.
  A window starts and ends at a whole second read between two one-second
  pauses, so a login just before or after it cannot fall inside it.
- **The harness** is the previous run's, with new log names. The Restore
  script is new, and the services script also runs its five packages with a
  template unit alone and prints the wrapper's plan where a row has no Update
  control.
- **Re-signing.** For A21 and A10's re-signed legs, two throwaway signing
  keys were generated on the target VM during the session, and the test
  repository's keyring held both public keys. The target signed the
  suite's `Release` again as each leg needed. The keys never left the VM,
  and the rollback removed them.
- **The account cases** (A4, A10's npm leg, A11, A16) ran from the desk
  VM. The target VM had the control account, `udpi-npm` with an npm
  prefix in its home, the root wrapper and the account helper (installed
  by the desk's install script), `is-docker` 2.2.1, a health command that
  fails on 4.0.0 while a marker file exists, and an unrelated bin link in
  the same prefix.
- **A40 and A2's remaining rows** ran from the desk VM, with `udpi-svc` on
  the target VM running the user service `udpi-web` (below).
- **C1** installed Debian's `docker.io` and the published Compose plugin
  2.35.1 (its SHA-256 checked) on the target VM.
- **Setup downloads.** The target image's apt mirror was too slow for the
  setup's own packages (`nodejs`, `npm`, `acct`, `python3-venv`, `auditd`)
  later in the day, so the setup scripts point the image's mirror list at
  the main Debian mirror before they install them. No case's package comes
  from there.

## Results

| Case | Where | Result |
|---|---|---|
| A1 | two VMs | **Passed.** No provider was configured, and the target was on local time (not UTC). Updated to 1.1-1 and verified, with no Pi process and no provider request. |
| A2 | two VMs | **Passed.** Each row had no Update control, `POST /updates` naming it was refused with its reason, and no run started. **Approval needed, and a `command` check:** the account npm card, before the owner's approvals of its origin and of its `command` check, read *Needs your approval: the command check runs only after you approve it on the card*, and the refused `POST` named the command step (step 8). **A root-owned npm prefix:** *Not available: the desk does not perform npm updates in a root-owned prefix.* **A program reader in system context:** a `registry_version` card (the root-owned `python3`) for a `self_update` item in a root-owned directory was refused when saved, at step 5: *a program reader is refused in system context*. As the card was never saved, the refused `POST` answered *The record no longer exists. Nothing was started*: it refused an item that is not available, and did not name the reader. **A method outside Stage 1:** a `pip` card for a venv in the home of the enrolled account `udpi-svc` was accepted, and its row read *Not available: the desk performs only apt and account npm updates.*; the refused `POST` gave the same words. **A root-owned venv:** a `pip` card was accepted as monitor only at step 7 (*no wrapper verb updates a pip item*), and its refused `POST` named that check. A `pip_version` card was refused at step 4, as not linked to the venv. |
| A3 | two VMs | **Passed** (A1's session). Outside the desk, only the clicked package and its unit changed. |
| A4 | two VMs | **Passed.** After the owner's origin and command approvals, the update installed 4.0.0 as `udpi-npm` through a transient user unit and was verified. The backup was kept on the desk, the unrelated bin link was unchanged, and none of the account's commands went to `sudo`. |
| A5 | two VMs | **Passed.** Every vector package was at its candidate and `install ok installed`, `dpkg --audit` printed nothing, and the tracked units were active. |
| A6 | two VMs | **Passed.** The record was saved, then the item was restored and confirmed: *failed, restored*, at 1.0-1. The second item was then updated. |
| A7 | two VMs | **Passed.** *Failed, not restored*; the host was quarantined, its other item skipped, and the lock held. The owner's Restore then restored it. |
| A8 | two VMs | **Passed.** Capture and stop; the host was quarantined, and **Restore** was offered and restored it. |
| A9 | two VMs | **Passed.** The plan that would remove a package and hold one back stopped for the owner's decision before any change, and nothing changed outside the desk. |
| A10 | two VMs | **Passed**, every leg; each ended *origin changed* with nothing run. **npm:** the account's npm configuration pointed at another registry after the click (*is-docker now resolves from the registry http://registry.invalid/, not the approved https://registry.npmjs.org/*). **apt:** the archive, the suite, the keyring, and another candidate (1.3-1 instead of 1.1-1). **Re-signed:** the suite signed by another key of the same keyring; another stanza `SHA256` for the same version; a `Release` valid at the click that expired while the item queued behind a slow sibling (*unresolved now: release_expired*). **Controls:** with nothing moved, the item was updated; with the same expiring `Release` renewed by the same key while the item queued, its pre-start recorded the renewal and the item was updated. |
| A11 | two VMs | **Passed.** Each of these was refused, with no Update control, `POST /updates` refused and no run: a uid shared with another account (the identity rule), the prefix owned by the control account, and the prefix owned by root. At enrolment, an account that resolves to uid 0 was refused, and the control account as a per-user login was refused when the card was saved. **Pi's account** (`update-desk-pi`, its `restrict` key replaced by the desk's plain key): a host card naming it as a per-user login was refused at enrolment, *update-desk-pi is Pi's account, which is never enrolled as a per-user account*, the enrolment revision unchanged and no login as the account. With the host card put back, a card for an npm prefix in its home was refused when saved, at step 5: *it is Pi's account*; `POST /updates` naming it was refused and no run started. **A literal `root` per-user login** (below): refused at enrolment, *root is never enrolled as a per-user account*, the enrolment revision unchanged, with no login as root. |
| A12 | two VMs | **Passed, with an inherited part.** The duplicate enrolment was refused, naming the host already enrolled. Two batches on one host ran one after the other. A scheduled health read was admitted before the update was clicked. Its first result was published about six seconds after the admission, the update took the lock less than 0.2 s after that, the host's other two results were published after the run ended, and no *Not working* appeared. The harness's search of the desk's log for an *overlapped* read printed nothing. This build does not establish the drain's effects. **Inherited** (Batch 2, accepted at P323): a read that outlasted the update's 60-second drain ended *overlapped*, was discarded and ran again once the lock was released. |
| A13 | two VMs | **Passed.** Stop item during the desk's restart of its unit (*stopped after change*, quarantined, then restored by the owner); Stop batch during its first item's restart (the next item *stopped, not started*); and a desk restart during the package step (the run *uncertain*, its root command followed again to its end, the host quarantined until the owner accepted it). No leg restarts the desk during a command through an account's login; the restart deadline of P355 fix attempt 2, and the bound on the follower's own calls after a restart (P358 follow-ups), rest on the `ud-exec` tests. |
| A14 | two VMs | **Passed.** A transport cut during `apt-upgrade` left the run *uncertain* and the host quarantined, with no restore sent. |
| A15 | two VMs | **Passed** (after A6's failing version, in one session). The journal could not be read. The record was saved partial, its journal part named as refused, and the restore went ahead: *failed, restored*. |
| A16 | two VMs | **Passed** (A4's session). Observed on the VM, not stubbed: the real wrapper, the sealed login, the account's user manager and `ud-xfer`. |
| A17 | desk VM | **Passed.** The host card's SSH host was the desk's own machine, and `udpi-npm` was an otherwise eligible per-user account (its own uid, a 0700 home). Stage refused its helper: *the host is the desk's own machine, where account methods wait until its state is protected (Part 3)*. The card was refused when saved, at step 5, `POST /updates` naming it was refused, and no run or transient unit started as the account. |
| A18 | two VMs | **Passed.** The full row stopped for the held-back package; without it, the others reached their candidates, and the excluded one was unchanged. |
| A19 | two VMs | **Passed** (A9's session). *Excluded package needed*, and nothing changed outside the desk. |
| A20 | two VMs | **Passed.** Each source shape read *unresolved*, with no Update control: a package in two sources, an unsigned source with `Trusted: yes`, `Allow-Insecure`, validity checks off, a fingerprint selector, an embedded key. The `!` restriction is credited through apt's own refusal: apt rejected the suite, so the check failed its refresh, again with no Update control. Every `POST /updates` was refused, and no run started. |
| A21 | two VMs | **Passed.** After the check, the repository renewed the `Release` with a new `Date` and `Valid-Until`, signed by the same key, and the run's own `apt-refresh` fetched it. The update proceeded, and the run record reads *the Release file of udpi-demo-a was renewed equivalently since the click*. The same refresh signed by another key of the same keyring was refused by the run's update step, *origin changed since the click*, with nothing installed. |
| A40 | two VMs | **Passed**, both variants (below). |
| C1 | two VMs | **Passed.** The compose card was accepted without adding the control account to the `docker` group. A system click with one package ticked ended *updated*; the verification's last look read the compose service as healthy, and the container kept running with no restart. |
| C leg | two VMs | **Passed** (below). The daily vector read met the wrapper's completed refusal, and the row named its cause. |
| B leg | two VMs | **Passed** (below). An excluded package that the verification's named read found removed, and that was back before the next sample, failed the run, and the record named it. |
| Chunked B leg | two VMs | **Passed** (below). An excluded package that the first of the named read's two requests found removed stayed in the record when the second was refused and the package was put back. |
| Pending triggers | two VMs | **Passed** (below). An apt item and a system run whose sets activate another installed package's trigger (`man-db`, and others) ended *updated*. |
| Awaited triggers | two VMs | **Passed** (below). The same, with `iso-codes` awaiting `sgml-base` and `gsettings-desktop-schemas` awaiting `libglib2.0-0t64:amd64`. |
| Several at once, and before the run | two VMs | **Passed** (below). Four to six packages with triggers pending at the checkpoint. A package left pending or awaiting before the click: *not started*, `dpkg_pending_work`, nothing changed, for the item and the system row. |
| Restore with triggers | two VMs | **Passed** (below). An apt item's automatic Restore and the owner's, and a system run's owner's Restore, with triggers pending and awaited. |
| The C library, and systemd | two VMs | **Passed** (below). Each family one version back: the failed run, its Restore, the clean run. |
| The realistic set | two VMs | **Passed** (below), on the unmodified image. Twenty-five packages, Docker's and Exim's own units among the tracked ones: the failed run, its Restore, the clean run, the owner's restarts made; services and containers as before each time. |
| The wrong-architecture cache | two VMs | **Passed** (below). The genuine arm64 archive of the installed version in apt's cache, the native one gone: refused with nothing installed, then the rebuilt native one, followed through a Restore. |
| Generated drop-ins | two VMs | **Passed** (below). A prefix's and a whole type's, on loaded services with no generated unit file: refused by the live check; the owner's way out worked. |
| The restart refused before the update | two VMs | **Passed** (below), for an apt item and the system row: *not started*, nothing changed, no quarantine. A stale view, and systemd re-executing itself during the judgment, refused nothing. |
| A trigger recipient whose script fails | two VMs | **Passed** (below). The card, the record, what Restore does and the owner's way out. |
| The kept archive's architecture at Restore | two VMs | **Passed** (below). A held host put back by hand: confirmed with the build that was installed, refused before the service was touched with another architecture's at that version. A replacement between the backup and the upgrade: refused before the package step. A set with no recorded architecture: Restore not offered, and refused when sent. |
| Ordinary services | both images | **Shown** (below). Fourteen services updated and restarted on each image, `ssh` and `chrony` among them; no restart was refused. Eight others had no Update control, for the reasons below. |
| The stuck host | two VMs | **Shown** (below), from the earlier build's failure to the owner's way out on this one. |
| Closing-inventory leg | two VMs | **Passed** (below). An excluded package removed after the last package look failed the run before its verdict, and the owner's Restore named it. |

The account session also ran the earlier targeted legs:
- the default prefix was refused four times, once per directory, each
  naming its `chmod g-w`;
- a failed command check after the install ended *failed, restored*,
  with the unrelated link kept;
- in the transient user unit, `npm` and `node` ran with `Umask: 0022`
  (sampled from their `/proc/<pid>/status`; only the unit's child before
  its `exec` was seen with the user manager's 0002), and after the update
  nothing under the prefix was group- or other-writable;
- an approval withdrawn while the click was queued ended *changed since
  the click*, with nothing run;
- a move away and back withdrew the enrolment. Stage and discovery were
  refused, discovery with *Enrol this host again before discovery*. No
  login reached the host until it was enrolled again.

## A literal `root` per-user login

So that the control is not empty, the desk's key was first added to
root's `authorized_keys` on the target VM, whose SSH server allows key
logins as root. A key login as root from the desk VM then succeeded.
A host card naming `root` as a per-user login beside `udpi-npm` was saved,
and its enrolment was confirmed. The confirmation was refused with *root is
never enrolled as a per-user account*. In that leg's window the target's
journal showed no SSH line naming root, no login as root, and four logins
as the control account. Those were the web enrolment's quoting and
identity probes, which run through the control login before the
capability probe refuses the card. The card was then put back.

## A40

The target VM's account `udpi-svc` ran the user service `udpi-web` (the
npm item's own program, serving `/health` on port 8091 on every
address). Its card was accepted, and the owner approved its origin. A
system click on the target's four synthetic system packages tracked it.

- **Healthy:** *updated*. The tracked item's `service` and `http` checks
  passed.
- **Another account's process on the port:** `udpi-web` moved to 8092,
  and a process of another account served the same files on 8091, so the
  URL still answered 200. The run ended *failed, not restored*, with
  *tracked item udpi-web (http): the unit udpi-web.service of udpi-svc
  does not listen on TCP port 8091*, and the host was quarantined. The
  HTTP read itself passed; the listener check failed it.

**What the runs read, and through which login.** A forced-command log on
`udpi-svc`'s key and process accounting on the target recorded every
command during the click.
- Through the control login (`update-desk`): `sudo` to the root wrapper
  for the system run's verbs, `dpkg-query`, `id`, and one `cat`.
- Through `udpi-svc`'s login, one login per run, at the backup's check
  and at each verification sample: `systemctl --user show --property=ActiveState,SubState --
  udpi-web.service`, then `ss -Htlnp`, and in the healthy run
  `/proc/<pid>/cgroup` of the listener's process. The commands ran under
  `env -i` with a fixed `PATH`, `LANG` and `HOME`, from `/`. The
  forced-command log gives each one's start time.
- The HTTP check went from the desk VM to the target's address.

**The order of the control-side machine read and the first request as
`udpi-svc`.** What the VM recorded is **end order** only. In the order
process accounting recorded processes ending, the control login's `cat`
ended before the first process of `udpi-svc` ended, in both variants.
Process accounting records the program, not its argument, and not when
it started. Kernel audit rules on reads of `/etc/machine-id` and on
program starts as either account were listed as loaded, but the audit log
held no record under either rule's key. So the start order, and that the `cat`
read `/etc/machine-id`, rest on the source and its regression tests, not
on the VM.

## Logins as Pi's account

The target's journal was read for logins as `update-desk-pi`:
- during each enrolment that named it as a per-user login: none;
- afterwards, when an enrolment or a capability re-check of the host card
  without it ran: the capability probe's check of Pi's account. That
  check logs in as it by design, to see that it answers as itself and
  whether its user manager answers. These are the fixed, unprivileged
  reads DESIGN 15.2.9 allows Pi's login outside a grant: `id -un`, the
  user manager's answer and version, and the account's linger state. They
  are not an incident grant, and no command came from a model.

## The C leg

On the target VM, with the four synthetic system packages pending and
the row offering its Update form, the architecture `i386` was added to
dpkg and a synthetic package for it, built on the target with
`dpkg-deb`, was installed with `dpkg -i` (`udpi-foreign:i386`, `ii`). A
re-check of an apt record, started through the desk's API, then read the
host's vector with the same reader as the daily pass.

- **The wrapper's request** (`apt-plan-system`): its state file recorded
  the unit's end as `exit-code`, `exited`, status 1, and its outcome the
  refusal `system_vector_multiarch`. systemd's journal for the request's
  unit read *Main process exited, code=exited, status=1/FAILURE*.
- **The desk:** the new vector was recorded as unusable, *an installed
  package is an instance of a foreign architecture*.
- **The row:** *System packages: no usable vector* with that reason, and
  no Update form on the page. No run started.

## The B leg

On the target VM the four synthetic system packages were pending, and a
system click ticked `udpi-sys-new` alone, leaving `udpi-sys-app` out (an
excluded package, installed at 1.0). A watcher on the target followed the
wrapper's request files.
- When the upgrade's request had ended and then the verification's
  whole-set read (`deb-installed` with no package named) had ended, the
  watcher removed `udpi-sys-app` with `dpkg -r`. The whole-set read's
  outcome listed `udpi-sys-app` 1.0 `ii`.
- The next request was the same sample's named read. Its outcome listed
  `udpi-sys-app` with no dpkg record.
- When it had ended, the watcher put the package back with `dpkg -i` of
  its own 1.0 package: `ii` again, about two seconds after the removal.
  Every later read found it installed.

The run ended after that one sample, *failed, not restored*: *udpi-sys-app
is no longer installed: it was when the run began; the excluded
udpi-sys-app is not at its frozen version 1.0*, and *Restore puts the
kept packages back, but cannot bring back udpi-sys-app*. Its inventory
step recorded the removal, its backup was not marked kept, the incident's
card part named `udpi-sys-app` in `removed` and `not_restorable`, and the
host was quarantined. The removal fell between two reads of one sample,
as the watcher's timing arranged, so this is one timed instance; the unit
tests cover the configuration-files-only state and the last package look.

## The chunked B leg

On the target VM a local signed suite of synthetic packages, made there for
the session, gave sixty-two pending packages. A system click ticked one of
them, `udpi-many-61`, whose new version needs five packages that were not
installed, so the verification's named read covered sixty-seven names and
took two requests. `udpi-many-00`, an excluded package, sorts into the
first. A watcher on the target followed the wrapper's request files.
- When the whole-set read had ended (it listed `udpi-many-00` 1.0 `ii`), the
  watcher removed the package with `dpkg -r`.
- The first request, of sixty-four names, listed it with no dpkg record.
  When it had ended, the watcher made `dpkg-query` not executable for six
  seconds. The inventory step recording the removal follows that request's
  end by 1.7 seconds.
- The second request was refused (`insecure_path`), and so was the sample's
  `dpkg --audit` read.
- The watcher then made `dpkg-query` executable again and put the package
  back with `dpkg -i`. A later request, of the incident's capture, found it
  `ii`.

The run ended after that one sample, *failed, not restored*: *udpi-many-00
is no longer installed: it was when the run began; dpkg's record could not
be read: refused (insecure_path); dpkg --audit could not be read*, and
*cannot bring back udpi-many-00*. The inventory step, the verification
step's `removed` and the incident's card (`removed`, `not_restorable`) named
it, its backup was not marked kept, and the host was quarantined. The refusal
was made by changing the target's `dpkg-query`, not by a wrapper fault.

## The closing-inventory leg

With the four synthetic system packages pending, a system click ticked
`udpi-sys-new` alone, leaving `udpi-sys-app` out. When the read after the
verified update that confirms the covered packages (the baseline, after the
last package look) had ended, the watcher removed `udpi-sys-app` with `dpkg
-r`; that took less than 0.1 s, and the account's closing inventory was
recorded about two seconds later.
- The closing inventory reported `udpi-sys-app` gone, and a step recorded
  that report. The whole installed set, read again as root, did not list it.
- The run ended *failed, not restored*, with *before the verdict:
  udpi-sys-app is no longer installed: it was when the run began (read again
  as root)* and *cannot bring back udpi-sys-app*. The verification that had
  passed stayed in the record, followed by a second verification step, not
  passed, whose `removed` named the package. The incident's card named it in
  `removed` and `not_restorable`, the backup was not marked kept, and the
  host was quarantined.
- The package was put back, and the owner's Restore ended *failed,
  restored*: *restored and confirmed; Restore could not bring back
  udpi-sys-app: removed during the run, outside what the backup covers*.

This is one timed instance. The unit tests cover the other dispositions
(the package found installed; the root read refused, failed, late,
stopped or *uncertain*; no loss) and the apt item's.

## The trigger legs

**At apt's checkpoint,** each request's record of dpkg's database was read
from the target. The pending and awaited triggers below are what it held,
and the step then went on to its configure and its trigger rounds.

- **An apt item, pending.** `rsync` (its unit `rsync.service` on its card):
  `man-db` was `it`, with `/usr/share/man`. One round ran `man-db`. The item
  ended *updated*.
- **An apt item, awaited.** `iso-codes` unpacked (`iU`) and already awaiting
  `sgml-base`, `sgml-base` `it` with `/usr/share/xml`. *Updated*.
- **An apt item's automatic Restore, pending.** The harness kept
  `rsync.service` stopped until the verification: *failed, restored*. The
  Restore left `man-db` pending again and its round ran.
- **The owner's Restore of an apt item, awaited.** The owner stopped
  `iso-codes` after its upgrade (*stopped after change*) and restored it:
  *restored and confirmed*, with the same awaited trigger in the Restore.
- **A system run, several.** Thirteen packages. At the checkpoint
  `libc-bin`, `libglib2.0-0t64:amd64`, `man-db` and `sgml-base` were `it`,
  and `gsettings-desktop-schemas` and `iso-codes` awaited two of them. One
  round ran all four. With `rsync.service` kept stopped the run ended
  *failed, not restored*.
  - **The owner's Restore** put every package back, with the same four
    triggers. It was not confirmed at first: a tracked synthetic item has a
    process check, and its daemon still ran the file the Restore had
    replaced, since a system run's Restore restarts nothing. The harness, as
    the owner, restarted it and restored again: *restored and confirmed*.
    The packages and the running services were those of before the run.
  - **The run again,** nothing injected: *updated*.
- **Before the run.** With `iso-codes` left `iW` and `sgml-base` `it` (by
  `dpkg --no-triggers -i`), and then with `man-db` `it`, the rows still
  offered their Update controls. Each click, of the item and of the system
  row, ended *not started*, `dpkg_pending_work`, and dpkg's record was
  unchanged. After `dpkg --configure -a` the item's next click ended
  *updated*.
- **`dbus`, `procps` and `systemd` as recipients.** A system run with
  `polkitd`, its libraries and `linux-sysctl-defaults`: six packages' triggers
  in one round (`dbus`, `libc-bin`, `man-db`, `procps`, `sgml-base`,
  `systemd`), through the failed run (a tracked unit kept stopped), the
  owner's Restore and the clean run.
- **The C library.** `libc6`, `libc-bin`, `libc-l10n` and `locales`: the
  `libc-upgrade` trigger makes `systemd` re-execute during the step. The
  failed run, its Restore (*restored and confirmed*) and the clean run
  passed.
- **systemd.** `systemd` and its family, eleven packages: `dbus`,
  `initramfs-tools`, `libc-bin`, `man-db` and `procps` pending. The failed
  run, its Restore and the clean run passed.

After each system run's Restore the packages and the running services were
those of before the run, and after the clean run the services were, with no
failed unit. After each of these requests nothing was left unsettled in
dpkg's record.

## The realistic set

On the target VM: Docker's engine, CLI, rootless extras, `containerd.io` and
its buildx and compose plugins; Exim (its daemon, base and configuration);
`rsync`; OpenSSL, its library and its legacy provider; `libxml2`; OpenSSH's
server, client and SFTP server; nginx and its common files; `iso-codes`;
`gsettings-desktop-schemas`; `libzstd1` and `zstd`; `passwd` and
`login.defs`. Twenty-five packages, each one version back. Two containers of a
Compose project ran under Docker. The desk tracked `docker.service`,
`exim4.service`, `nginx.service` and `rsync.service`, and the row listed them
as the units it would restart.

The image was not changed. `ovsdb-server.service`, which its netplan unit
wants, and `sendmail.service` and `postfix.service`, which Exim's unit
conflicts with, all read *not-found*.
- **The run, `rsync.service` kept stopped after the upgrade:** *failed, not
  restored*, for that reason alone.
- **The owner's Restore:** *restored and confirmed*. The 373 packages of
  dpkg's record, the 19 running services and the two containers were those
  of before the run.
- **The run again, nothing injected:** *updated*. Each of the four restarts
  was judged *allowed* before the upgrade and made after it, and the units
  were verified. The services and containers were as before, nothing was left
  upgradable, and `dpkg --audit` printed nothing.
- **Exim's three packages again, as an apt item** with `exim4.service` on its
  card: *updated*, its unit restarted; services and containers as before.

## The wrong-architecture cache

On the target VM `rsync` was one version back, amd64, with no foreign
architecture known to dpkg. The sources no longer offered that version, the
wrapper's saved store was empty, and apt's cache held one archive of it:
Debian's own arm64 build, from Debian's archive of earlier packages.
- **Nothing matches** (`dpkg-repack` not installed): the click ended *not
  started: backup failed*, *no .deb of its installed version can be kept*. The
  wrapper logged that no source gave the amd64 archive. Nothing was installed.
- **`dpkg-repack` installed:** the backup kept the rebuilt archive; the
  manifest and the kept file read amd64. `rsync.service` was kept stopped until
  the verification: *failed, restored*, *restored and confirmed*, with `rsync`
  amd64 at its earlier version again.
- **Both archives cached,** arm64 and amd64: the kept file was the amd64 one,
  from the cache, and the item ended *updated*.

## Generated drop-ins

A generator on the target VM wrote a drop-in with `StartLimitAction=reboot`
once the updated package was at its new version, so it appeared at the
`daemon-reload` after the package step. No generator wrote a unit file.
- **A prefix** (`udpi-demo-.service.d`), while `rsync` was updated: the live
  check refused, `unit_reboot_action`, naming `udpi-demo-a.service`, a loaded
  service of another package. *Failed, restored*; with `rsync` back, the
  generator wrote nothing and the Restore's own live check passed.
- **The whole type** (`service.d`), on a package that triggers nothing: the
  live check refused the same way, naming a service of the image. The
  automatic Restore was refused too, by its own check of the units, naming the
  generated file: *failed, not restored*, quarantined. The owner removed the
  generator and restored: *restored and confirmed*.
- **The whole type, with a trigger recipient:** `rsync` left `man-db`'s
  trigger pending, and the check of `man-db`'s units refused first, so its
  script was not run. The automatic Restore was refused, `dpkg_pending_work`.
  The owner removed the generator, ran `dpkg --configure -a` and restored:
  *restored and confirmed*.
- **The generator gone:** *updated*.

## The restart refused before the update

`rsync.service` had a drop-in that requires a unit that is not there. Its card
had been accepted before.
- **An apt item:** *not started: the restart of rsync.service after the update
  would be refused: unit_query_failed at udpi-missing.service (not-found);
  nothing was changed*. The 337 packages of dpkg's record were the same, its
  status file had not been written, the unit had not been restarted, and no
  hold was left.
- **The system row:** the same, with the same words.
- **The owner's next step:** the drop-in removed, the same row clicked again:
  *updated*, the restart judged *allowed*, then made.
- **A transient state:** with another drop-in written and not yet loaded (a
  stale view), and six re-executions of systemd while the judgment ran, the
  judgment went on (it logged one stale view) and answered *allowed*; the item
  ended *updated*.

In a session on an earlier round's interim build the six re-executions came as
the request was being submitted. systemd did not answer the submission, and the run ended
*uncertain*, as for any root request (PLAN, *P361 follow-ups*).

## A trigger recipient whose script fails

On the target VM `man-db`'s installed maintainer script was made to exit with
an error when triggered. `rsync` was updated, with its unit on its card.
- **The run:** `man-db` had its trigger pending at the checkpoint; its round
  failed. `rsync` was installed and configured at its new version, and
  `man-db` was half-configured (`iF`). *Failed, not restored*: the automatic
  Restore was refused, `dpkg_pending_work`, before any change. The record's
  host part held `dpkg --audit`, naming `man-db`.
- **The card** showed the recovery sentence, and offered **Restore** and
  **Accept the host as it is**. The owner's Restore at that point was refused
  the same way, and the host stayed quarantined.
- **The way out:** the script repaired, `dpkg --configure -a` settled
  `man-db`, and the owner's Restore ended *restored and confirmed*. The
  sentence was then gone. A re-check asked while the host was held was
  answered *host_busy*; it ran after the decision, and the next click ended
  *updated*.

## The kept archive's architecture at Restore

On the target VM `rsync` was one version back, amd64, with its unit on its
card. A second build of that version, the same but for its `Architecture`
(`all`), was made on the target. Where the host is *held* below, `man-db`'s
maintainer script failed when triggered, so the update ended *failed, not
restored*; the owner then finished dpkg's work and put `rsync` back by hand.
- **With the build that was installed:** the owner's Restore had nothing to
  restore. It was *restored and confirmed*, the comparison vector naming amd64
  under dpkg's lock, and the unit was started.
- **With the other build at the same version:** the Restore refused at its
  first guarded step, the unit's stop, *`host_changed` (rsync)*. `rsync.service`
  was neither stopped nor restarted and the backup was unchanged. Only
  **Accept the host as it is** was offered then.
- **A covered set that names the whole change:** one `backup apt`, and the
  upgrade carried the recorded architecture. *Updated*.
- **The other build installed between the backup and the upgrade:** the
  upgrade was refused, `host_changed`, before its package step; the host was
  quarantined and nothing was restored.
- **No recorded architecture.** With the host held and the desk stopped, the
  manifest and the desk's record were rewritten as an earlier build left
  them. The batch page said why, where the archives are, and what the steps
  by hand do not confirm or undo. It offered no Restore. One sent anyway was
  refused with the same words, and no request reached the host. The page's
  steps put the package back.

Tests, not this run, cover the wrapper's own refusal of such a set, its
`restore_unverified`, such a set met by a run's dispatch, and an answer to
`service restart-check` that is no judgment of the unit asked: an outer check
refuses before a VM can reach the first three, and the last needs a wrapper
that is not the trusted one.

## Ordinary services

On each image, one service at a time: the package put one version back, from
the sources or from Debian's archive of earlier packages, its service unit on
its card, the item clicked. Docker was installed on the cloud image. "Judged"
is the answer before the upgrade, and "restarted" is the unit's invocation
changing.

| Service | Cloud image | Plain installer image |
|---|---|---|
| `cron`, `systemd-timesyncd`, `rsyslog`, `nginx`, `unattended-upgrades`, `fail2ban`, `memcached`, `haproxy`, `avahi-daemon`, `at` (`atd`), `vsftpd`, `exim4` | judged *allowed*, updated, restarted, active | the same |
| `openssh-server` (`ssh`), `chrony` | judged *allowed*, updated, restarted, active | the same |
| `valkey-server`, `mariadb-server` | card accepted; no Update control: the wrapper refuses the plan, `unit_link_unsupported` | the same |
| `postfix` | card accepted; no Update control: *Origin unresolved (ambiguous)* | the same |
| `cups` | no Update control: *cups.service does not belong to the item* (another package of the source ships it); the wrapper refuses its plan too, `unit_link_unsupported` at `/var/cache/cups/rss` | the same |
| `bind9` (`named`), `snmpd`, `dovecot-core` | no Update control: *Origin unresolved (ambiguous)*, the candidate is listed by more than one of the sources | no Update control (the same packages and sources) |
| `samba` (`smbd`) | nothing to update: no earlier version could be installed | the same |

**No restart was refused** on either image.

**The five packages that ship a template unit** (`sshd@.service`,
`valkey-server@.service`, `mariadb@.service` and two sockets,
`chrony-dnssrv@.service` and its timer, `postfix@.service`) ran twice on each
image, in the whole list and alone, with the same outcome. All five cards were
accepted with their unit, where before all five were monitor only.
- **Two were updated by their own row:** `openssh-server` and `chrony`.
- **Three were not.** The wrapper's plan for `valkey-server` is refused at
  `/etc/valkey/valkey.conf` and for `mariadb-server` at
  `/usr/lib/mysql/plugin/auth_pam_tool_dir/auth_pam_tool`, by its check of
  the packages' units, which did not change. The rows say *The candidates'
  origins were not read*, not that reason; the harness read it from the
  target. `postfix`'s candidate is ambiguous as the others above are. Their
  restarts were not judged or made, and their services have no credit.

The batch of 128 instances and the limit of 512 units are the tests'; no VM
reached them.

## The stuck host

On `fb399ae`'s build, the earlier one, an Update of `rsync` ended *failed,
not restored*, as on a representative test machine: *`host_changed`; another
package manager may have changed it*, with `rsync` unpacked and not
configured (`iU`) and `man-db` `it`. The wrapper's output said dpkg's
database could not be read (`package_query_failed`).
- **What that build offered:** **Accept the host as it is**, and no Restore.
  A posted Restore was refused (*only Accept the host as it is*). A posted
  Update made a batch that waited, *pending*, with no root command, while
  the host was quarantined.
- **This build, installed over the same desk state:** the installed wrapper
  read as not current until the owner ran the install command again. The
  page then offered the same, and a posted Restore was refused with the same
  words. A posted Update was refused as out of date.
- **After Accept,** with nothing done on the host: the item's installed
  version read *unknown*, it had no Update control, and a posted Update was
  refused (*the installed reader failed*). The system row had no Update
  form. dpkg's record was unchanged.
- **The card on this build** showed the recovery sentence, after the install
  and after Accept.
- **The way out:** `dpkg --configure -a` on the host configured `rsync` and
  ran `man-db`'s trigger. After a re-check the item was read again. Put one
  version back, it was updated by this build: the trigger pending at the
  checkpoint, one round, *updated*.

## Sessions

Every case and leg ran once on the same staged build, in thirty-nine sessions,
each rolling both VMs back before and after. The Restore legs, the refused
restart, the wrong-architecture cache, the generated drop-ins, the failing
recipient and the realistic set ran first, then the trigger legs, the stuck
host, the B, chunked B, C and closing-inventory legs, A40, the account session
and C1, the services, and the apt cases. Harness matters:
- **Nothing was rerun.** One queue of two sessions was stopped by hand between
  them, seconds into the second's rollback, because the first had run long
  (package downloads were slow) and the second would not have fitted the
  queue's time limit. That session, the services on the cloud image, then ran
  whole on its own.
- **Preflight.** The Restore legs, the template services and others ran on
  earlier builds of these two rounds and on this one before the code was
  reviewed. Those sessions are not counted.
- **The comparison.** Each session that repeats one of the previous run was
  compared with it: the outcome lines are the same but for times, ids, keys
  and addresses, the reads each request makes, the sampled processes, waits
  for the lists' lock, and the five packages with a template unit.
- **PyPI** could not be reached by the desk three times while A2's `pip` card
  was saved in the A40 session; the script asks again, and the fourth was
  accepted.
- **A14** took eight minutes longer than before to end: the harness waited
  that much longer for its own SSH after the cut it had made. The outcomes and
  their times before that are as before.
- **The account session** ran once. The count of logins as the control
  account or `udpi-npm` while the enrolment was withdrawn was 0. The counts
  above zero, each login with its time in the log, are the re-enrolment's
  own reads, the enrolment probe as the uid 0 account, the capability
  probe's check of Pi's account, and the web enrolment's probes through the
  control login in the literal-root leg. The one login as root is the
  control, before that leg.
- **A2's `pip` session and A17** passed on their first try. A17's log has each
  `udpi-npm` login with its time.
- A preparatory note in A10's control session (a second repository line
  for A20's sources) stopped on a harness argument error before the case,
  as in the earlier runs; the control's own re-check and update then ran. In
  A20's session the harness's own `apt-get update` twice waited for the lists'
  lock.
