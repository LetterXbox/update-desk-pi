# Standalone Update Desk Pi — owner requirements

Recorded 2026-10-22 from the owner's update-planning conversation.

## Product boundary

- Separate project, folder and Git repository from the private local Update Desk.
- Public open source on GitHub. Prepare a sanitized standalone release; do not copy the history of the owner's private server project or private operational material. Repository naming, license and third-party notices belong to release preparation.
- Rust core application; Pi is an interactive side assistant for discovery, explanation, update proposals and approved update work. Pi integration must use its supported interfaces; Node/Pi runtime dependencies must be disclosed, not described as a fully Rust agent runtime.
- The private local Update Desk continues using T3 Code. This project must neither replace its T3 integration nor migrate its inventory, state or credentials.
- Opus 5.5 owns implementation and interface design; GPT-6 Astra reviews.

## GUI provider and API-key configuration

- A first-run/settings GUI lets the user select a supported provider, API base URL where appropriate, model and API key. Normal setup must not require terminal commands, editing config files or pasting keys into assistant chat.
- Support saving, replacing and deleting credentials. Mask saved keys; never return the saved secret through ordinary settings/transcript APIs. Show whether a key is configured.
- Store secrets on the user's own installation in an appropriate private credential store. Never commit them, log them, put them in URLs, include them in model prompts or send them to a project-operated service. Authenticated transport and request/CSRF protection are required for settings changes.
- Provide an explicit connection-test action with sanitized errors. Explain when a test makes a potentially billable model request. Never claim a successful test without performing the advertised check.
- Provider/model settings are installation-specific; bundle synthetic examples, not the owner's existing Pi profile or private endpoints.

## Deterministic core and assistant authority

- Deterministic installed/latest/eligible version evidence, source timestamps, channels/pins, ownership and exclusions remain authoritative. Missing, stale or offline evidence is explicit.
- Pi can ask questions, use bounded discovery tools, explain releases and propose actions. It cannot authorize its own updates or bypass the website's exact approved snapshot.
- Backend-enforced owner approval freezes exact hosts, versions, artifacts, package/backup/restart plans and expiry. *(Refined by owner decision 13 of 2026-10-25: an acknowledged unpinned step freezes its target version and effect set, and is revalidated before dispatch, but its artifact bytes are not frozen.)* Agent credentials/tools must not offer an unrestricted alternate route around that approval boundary.
- Completion reports remain claims until an independent installed-version/path recheck confirms them.
- Scope and schedules start unset; users choose them explicitly. Never infer a timezone or ship the owner's preferences as product defaults.
- Generic host definitions and adapters, no fixed private server addresses, named owner threads, local SSH key paths or credential files. Read-only/offline functionality should remain useful when no model is configured.

## Delivery approach

Prepare an Opus-authored product/integration design and implementation plan before changing interfaces. Preserve the established inventory/review workflow while designing the additional Pi interaction and GUI setup explicitly. Test with fixtures and fake transports first. No deployment or real upgrade is authorized by this specification.

## Owner additions (2026-10-25)

Recorded after the first owner trial against a disposable VM and a prior-art
study ([research/prior-art-20261025.md](research/prior-art-20261025.md)).

- **Only the version check is deterministic.** Inventory discovery and
  updating are AI-assisted. The check is the frequent, repeated part, and it
  must stay reproducible and work with no model configured.
- **AI-assisted discovery.** Discovery is mostly a one-time task per host,
  and fixed listing commands cannot cover everything a user installed, such
  as the plugins and skills of an agent harness or apps installed by
  hand. The assistant explores each host and proposes what to track,
  including how each app's version is read and how it is updated.
- **Exploration runs read-only commands from an allowlist automatically.**
  Any other command becomes a proposal the owner reviews.
- **Owner-directed discovery.** The owner can tell the assistant what it
  missed or how something is managed (for example "use Homebrew on this
  Mac" or "find how this harness updates its skills"), and the assistant
  searches for that specifically. Discovery must not depend on model
  quality: deterministic listers still run, the owner can add records by
  hand, and a weak model's mistakes must be rejected or visible, never
  silently accepted.
- **Homebrew** (macOS and Linux) is a supported package manager.
- **Unpinned update steps** (methods that cannot fix the artifact, such as
  `brew upgrade` or a plugin manager's own update command) may be approved
  with safeguards: a separate acknowledgement, a frozen target version,
  a check just before running that stops if what would be installed has
  changed, and a strict version check afterwards (DESIGN 4.2).
- **AI-assisted updates are in v1.** This supersedes decision 5 of
  2026-10-22. The assistant may supervise an approved update and help when
  something unexpected happens. The owner still approves exactly what runs.
- **Record card.** Each tracked app has a documented record that the
  assistant drafts and the owner approves. The card states:
  - what the app is and where it comes from;
  - which host it is on, and how it was installed;
  - how its installed version is read;
  - which website or API the check fetches, and what data it expects there;
  - how the app is updated;
  - who supplied each part.
- **Product-owned assistant capabilities.** The predefined tools and the
  procedures for discovery, writing records and supervising updates ship
  with the product, so a user does not have to write them. Third-party MCP
  servers and skills are not part of v1 unless the owner decides otherwise.

## Owner input (2026-10-29): replace the private desk; every row selectable

Three messages relayed from the owner's use of the separate private desk,
handled together. The third, on the private desk's removal and the
testing order, is at the end of this section.

**1. Every row with an update is selectable.** In the owner's words: "All
rows should be selectable. That's the reason why I created this. Also I
remembered I could request T3 code directly to update those so I think they
can be updated easily."
- Every row that shows an available update can be selected and approved.
- The selected items are handed to an agent, which performs the update.
  The desk no longer only runs a few pre-verified recipes.

**2. This product should eventually replace the private desk.** It covers
what that desk monitors:
- several SSH hosts;
- each host's OS package rows;
- Homebrew on a Mac;
- self-updating apps;
- npm, pip, dpkg and GitHub-tracked apps.

It also includes the fixes the private desk gained after the split on
2026-10-22. The private desk itself is not changed.

**Lessons from the private desk,** stated generally:
- **Too few rows could be acted on.** A per-item allowlist of reviewed
  update recipes left most rows unselectable. Package-manager rows were
  information only, and rows without an upstream checker could never be
  selected.
- **A handoff must be exercised end to end.** A "send to agent" step that
  was modelled but never switched on meant approved work was never
  delivered.
- **A wrong comparison becomes a wrong update.** Once every row can be
  acted on, a mistake in comparing versions turns into a wrong update.
  For example, a Debian-packaged app (`2.4.1-1`) compared under semver with
  its upstream (`2.4.1`) looks out of date.
- **Reading can change the host.** Running a package manager's query
  command can write: a Homebrew read cloned a tap. Reads must never run
  the software they read. (DESIGN 3.7 applies this to package managers
  and updaters. A reviewed version probe that runs the program itself,
  and the other sources of verified evidence, stay as they were.)
- **A package's version is not enough.** The dpkg version alone misses
  removed or half-installed packages.
- **OS package rows need their own evidence.** "No newer" may only be
  shown when the host's refresh and settings prove it.
- **The rest are hardening:** proxy authentication, state-path symlinks,
  durable records before acting, and safe database creation.

**Status.** DESIGN 3.7, 5.7 and 9.5 design the fixes that depend on no
choice. Parts conflict with accepted requirements above:
- exact approved plans;
- no alternate route around approval;
- the assistant never running commands the owner did not trust;
- not replacing or migrating the private desk;
- password-based recent authentication.

DESIGN 5.6 lists these conflicts and the owner's choices. Nothing accepted
is reversed until the owner chooses.

**3. The private desk is decommissioned; testing order** (third message,
2026-10-29).
- **The private desk no longer runs.** Its service, releases and state
  were removed. Its source stays readable for logic, under the same rules
  as before: nothing private enters this repository.
- **Its edge stays for this product to reuse.** The owner keeps the
  reverse proxy in front of it unchanged. This product takes over the route
  by meeting the proxy's contract, without changing the proxy:
  - listen on a configured loopback address and port;
  - accept only the configured trusted peer, a configured boundary header
    carrying the shared secret, and a configured identity header naming
    the owner;
  - serve the fixed stylesheet without those checks, for a health probe.

  The design expresses this generically, as a trusted reverse proxy that
  the owner configures at deployment (DESIGN 9.5). The hostname, header
  names, secret, paths and archive are private and never appear here.
- **Credentials are not carried over.** Nothing in the private desk's
  archive is reused silently, including an old agent-host grant.
  Credentials follow the GUI key design (DESIGN 6.5).
- **Testing order** (DESIGN 13, decision 23):
  1. a disposable test VM first;
  2. the owner's own servers, only after the VM stage passes and the
     owner says go ahead.

  The existing gates still apply: no deployment, live upgrade or public
  push without the owner's go-ahead. When the VM stage passes, it is
  reported and the owner is asked before the real servers (PLAN,
  Acceptance stages).

## Owner decisions (2026-11-01): Pi performs updates; checker-accepted cards

Recorded from the owner's answers on 2026-11-01. They resolve the owner
choices Q1 to Q6 (DESIGN 5.6) and replace the parts of the sections above
that require an exact, frozen approval of every command. DESIGN 14 designs
them.

**The goal, in the owner's words, restated.** Pi is the harness. Given a
small set of prompts, it returns a structured format that a deterministic
checker accepts. Given the owner's click on Update, and another small set of
prompts, it performs the update by itself. The owner made this project so
that an AI catches the unpredictable parts, such as something that breaks
after an apt upgrade, and tries to give a solution first.

**Record cards**
- Pi's record cards are accepted **without the owner's approval**.
- A **fully deterministic checker** accepts or rejects each card:
  - the card is in the correct format;
  - the checker fetches the URL Pi gave, and really reads a latest version
    from it;
  - the checker reads the installed version on the host with the card's
    method. (Added by Opus; accepted by the owner.)
- A rejected card goes back to Pi with the checker's reason. If it still
  fails, the row says it is not tracked, and why.

**Discovery, in two steps**
1. Search the hosts on the local LAN, so the owner chooses which to include.
2. On each chosen host, discover what is installed and whether each item
   can be updated reliably.

**Updates**
- **Pi performs every update**, including OS packages. The planned built-in
  updaters for apt packages, container images and archives are dropped, and
  the built-in npm updater is retired. Every update goes through Pi.
- **The owner's only action is clicking Update.** There is no further
  approval, password confirmation or per-step prompt (Q6).
- **Every row with an update can be updated** (Q1), with Pi using a generic
  procedure and choosing its own commands (Q2, Q3).
- **After an update,** the installed version must be **equal to or newer
  than** the target (Q4), because a newer release may appear after the
  check. Whether the app still works is also verified, like a regression
  test.
- **When the app does not start after an update,** Pi first tries to find
  and test a fix. If none works, it restores the backup. The website then
  shows what happened, what Pi tried, and the options.
- **A major version jump needs no extra question,** because the owner sees
  the target version before clicking.
- **Rebooting a host, or removing a package, needs a new approval.**
- **When one item fails,** the others in the batch continue.
- **Pi may use sudo,** through a safe design (DESIGN 14.4). The owner
  accepted a dedicated account on each host, a sudo allowlist written by
  the desk and installed by the owner, commands only through the desk during
  an update the owner started, and a backup before every change.

**Transport.** Plain HTTP on the LAN is enough. The project does not require
HTTPS or a reverse proxy, and the page shows no notice about it. A user who
needs remote or HTTPS access can set up their own proxy (DESIGN 9.5 remains
an option).

**Replacing the private desk (Q5).** Feature parity only, built through
discovery in this project. *(Updated 2026-11-20: the owner removed the
private desk for good, with its catalog and route, so there is nothing to
import.)*

**Tokens.** Pi was chosen because it is light and should use fewer tokens
than larger harnesses. Prompts stay as short as possible. Token use is
measured, and the README shows a baseline of how many tokens the tool uses
and what that costs.

**Model for real tests.** Owner decision (2026-12-02): OpenAI's
`gpt-5.4-mini` through an OpenAI-compatible endpoint, and the latest Pi
release (1.7.0), once it passes the compatibility gate. Every test run may
make real calls on the owner's account. The desk's key reaches its settings
without passing through chat or the repository.

**Automated testing.** The full test is automated, on the owner's existing
disposable test VM only, with no other hypervisor or cloud target for now.
- Real packages are installed, some at older versions.
- Real agent harnesses with plugins are installed for discovery to find:
  DeepSeek Harness (`dsh`), OpenCode and Pi.
- The website is used from a browser on another machine on the LAN, as a
  user would: discovery, selecting some updates and deliberately leaving
  others out, and clicking Update.
- The test then checks, outside the desk, that the selected packages were
  updated and the others were not.
- LAN host discovery is tested only against the test VM itself in this
  round. A real-LAN test comes later.

**The rules change.** The owner authorized rewriting the rules on exact
approval. The owner's click is the authorization. The checker, not the
model, decides whether a card is accepted. Pi chooses the commands, within
the limits of DESIGN 14. The independent check after an update stays.

## Owner answers on the designer's additions (2026-11-01)

Recorded from the owner's answers on 2026-11-01 to the seven additions of
DESIGN 14.12. DESIGN 14.13 designs them.

- **Installing packages during an update needs no extra approval** when it
  uses apt or a root npm install, including new packages Pi needs for a
  fix. Removing a package and rebooting still need a new approval.
- **A failed restore skips the host's other items:** the owner asked why a
  restore could fail; the answer is in DESIGN 14.13. Kept.
- **A row the desk cannot perform or restore has no Update control:**
  confirmed.
- **Old apt package files:** keep a local copy, so an apt item stays
  restorable after its version leaves the mirror.
- **Password:** the desk has **no password by default**. The owner can turn
  one on in Settings.
- **Reboot-capable services:** explained to the owner (DESIGN 14.13).
  systemd's own shutdown units are exempted, so `systemd` updates are not
  refused.
- **A restore removes packages the same run newly installed:** confirmed.

## Owner decisions (2026-11-06)

- **Adding hosts:** one at a time, through host enrolment, optionally with
  the host key fingerprint the owner expects. There is no LAN host scan;
  this replaces step 1 of *Discovery, in two steps* above. Step 2 is
  unchanged. (DESIGN 13, item 43.)
- **systemd's special-boot targets:** `system-update.target`,
  `storage-target-mode.target` and `initrd.target`, shipped by systemd 257,
  join systemd's exempted shutdown units, so that `systemd` updates are
  not refused, as the answer above intended. (DESIGN 13, item 44.)
- **The `service` reboot check is bounded:** when Pi starts, stops or
  restarts a service, the wrapper checks the service and what it pulls in,
  stops and restarts that spread to running units, the units that trigger
  it, and automatic restarts. It refuses what it cannot judge. Ordinary
  services must pass. Rarer systemd timing effects are recorded as known
  limits and tested on the VM; apt's own service restarts share them.
  (DESIGN 13, item 45.)
- **After a desk restart,** clicked items that had not started resume
  automatically, within their click's 6-hour expiry and after the
  pre-start checks. (DESIGN 13, item 46.)
- **Stop:** the batch page offers Stop on the running item and a Stop
  batch that also cancels the items not yet started. (DESIGN 13,
  item 47.)
- **Pi's commands do not share the desk's control account.** Pi still
  performs the update, but on each host its own shell commands for
  system-level items run as a separate account, created by the install
  script. The account the desk uses to talk to the root wrapper is kept
  clean, and Pi never runs anything as it, so the desk's checks of Pi's
  work stay independent. (DESIGN 13, item 48.)
- **User-level backups and restores are confirmed as root where possible.**
  Wherever the host's root wrapper works, the desk reads a user-level
  item's paths as root and concludes a good backup or *restored* only when
  they match its own kept copy. Where the wrapper cannot read them (no
  systemd, macOS, or a home on a network or FUSE file system), the desk
  concludes on the account's own evidence and labels the result *not
  confirmed as root*. (DESIGN 13, item 49.) The owner decides where that
  is: on a host with a working root wrapper the root check is always
  required, unless the owner ticks the host setting *user files are on
  network storage*; then a read the wrapper refuses falls back to the
  labelled result, while a mismatch still fails. The desk does not guess
  from the host's mount configuration. (DESIGN 13, item 50.)

## Owner decision (2026-11-16): deterministic updates; Pi discovers and firefights

Recorded from the owner's message of 2026-11-16, in their words:

> I was proposing this project to have a PiAgent do the discovery and then
> build up an update list, right? The update list checks for updates
> deterministically and the update itself is handled by PiAgent.
>
> After thinking through it I think the update itself should also be
> deterministic because an update usually is simple code, such as
> `apt update` or anything else like it. A wrapper on a web page is good
> enough for checking daily for updates or anything like it. Where Pi comes
> in is when the update fails or, after the update, the code just stops
> working. Then the user can involve PiAgent to check.
>
> What Pi is trying to do here is, first of all, check through the whole
> environment and then give a formatted list to the website to help it
> build an inventory of apps to update. On the other side Pi and our
> project are providing enough context, like formatted context, to PiAgent
> to have it solve the issue cleanly. I think this change will also make
> our account designs much easier because PiAgent only performs as a
> firefighter to fix those, so only under those cases is admin access
> given

**What it supersedes.** In *Owner decisions (2026-11-01)*, the **Updates**
block's "Pi performs every update" and "Pi may use sudo" rules, and Q2 and
Q3 (Pi choosing its own commands). It also supersedes the dropped built-in
updaters (DESIGN 14.10), which return as the update path. The rest of that
section stands: checker-accepted record cards, discovery, the owner's click
as the only authorization, version equal to or newer than the target, a
backup before every change, a separate approval for rebooting or removing a
package, and a failure that does not stop the rest of the batch.

**The three roles now:**
1. **Discovery (Pi).** Pi explores each chosen host and returns a formatted
   inventory list. The deterministic checker accepts or rejects each card,
   as before. Exploration stays read-only.
2. **Checking and updating (the desk, deterministic).** The desk checks for
   updates and, on the owner's click, runs the update itself. No model is
   involved, and it works with no model configured.
3. **Firefighting (Pi, owner-started).** When an update fails, or the app
   stops working afterwards, the owner can call Pi in. The desk gives Pi a
   formatted incident context. Only then does Pi get administrative access.

**Choices adopted by the coordinator** under the owner's standing
instruction of 2026-11-16. Each is reversible by the owner, and each is
subject to an Astra contract review before code:
- **Where an update command comes from.** A card names one of a closed set
  of built-in update methods (for example apt, Homebrew, npm, pip,
  container image, release archive), with typed parameters the checker
  validates; the desk builds the command itself. A card cannot carry a
  free-form command that runs without the owner: a custom update command
  needs the owner's one-time approval on that card. Otherwise Pi's
  authority would only move from run time to card-writing time, and model
  output never authorizes action. Consequence: "every row with an update
  can be updated" (Q1) narrows to rows with a built-in method or an
  owner-approved command.
- **The firefight grant.** The owner starts it, per incident and per host;
  it is time-limited, logged in full, and revoked when the incident is
  closed. Pi never starts one itself, and a failure never starts one
  automatically. Rebooting or removing a package still needs its own
  approval.
- **What is not claimed.** After a firefight, the desk does not claim that
  anything on that host is independent of Pi. It says so on the host,
  rather than trying to prove separation during an incident.
- **What happens to the account design.** Task 28b's separation work is
  re-triaged, promise by promise: kept, retired or reshaped for the new
  roles (PLAN Task 28b). The root wrapper and the sudo allowlist are
  expected to stay, with the desk's deterministic updater as their caller.

**The owner's answers on the new design (interview, 2026-11-16):**
- **When an update's post-update check fails,** the desk first saves the
  incident record (logs, versions, the health-check output, the journal),
  then restores the backup automatically and marks the row failed. No
  model is needed for that. A firefight starts from the saved record, and
  Pi may re-run the update inside the incident to reproduce the fault.
- **During a firefight,** Pi first investigates read-only and then
  proposes a fix plan. The owner's one approval lets it carry out that
  plan with administrative access; anything beyond the plan needs a new
  approval. Rebooting or removing a package still needs its own approval.
  The desk's deterministic checks, not Pi's report, decide the result.
- **"The app still works"** is decided by a typed health check on each
  card, from a fixed set: a service is active, a process is running, a
  command exits 0, or a URL returns the expected status. Pi proposes it
  during discovery, and the checker runs it once on the current version
  before accepting the card, rejecting a check that already fails. A card
  without one gets the version check only, and its row says so.
- **No update runs without the owner's click** for now. The desk checks
  daily and shows what is available. An automatic-update setting may come
  later.
- **Discovery runs only when the owner asks** (Discover on a host). There
  is no scheduled rediscovery.
- **OS packages on a Debian host:** both a host-level *system packages* row
  (a normal upgrade of everything pending, never removing a package; an
  upgrade that would remove or hold back packages stops and asks) and the
  individually tracked packages' own rows. The owner chooses per click.
- **Notifications:** the desk's own web page only, for now. No email,
  push or webhook.
- **The goal for this stage,** in the owner's words: "a workable web app
  that can handle the update on a tested linux server". Until then the
  coordinator continues on its own recommendations.
- **Firefight shape** (the owner's choice after an independent design
  check, 2026-11-16): **root for the incident.** After the owner approves
  Pi's plan, Pi's own account gets root on that host for that incident,
  and loses it when the incident closes or times out. The owner accepted
  that staying within the plan, and asking before a reboot or a package
  removal, are then rules Pi keeps rather than ones the desk can enforce.
  The desk logs every command Pi runs through its tools, detects a reboot
  or a package removal afterwards from the host's own records and shows
  it, and labels the host as one where Pi held root.
- **What reaches the AI provider:** the desk redacts the incident record
  and Pi's investigation output, then sends them without a separate
  confirmation. In the owner's words: "Do redact and send. I think there
  are existing deterministic ways to do the check." The redaction uses an
  established deterministic secret-detection rule set rather than
  home-made patterns.

## Owner decision (2026-11-22): a server install, open to a native client

The desk is installed on a server, and the website is one way to use it.
In the owner's words: "I want to leave the web version open to a Mac, easy
to adapt to a Mac, because it will be a server install for the web version.
The Mac version should be connected to that server." The model is a server
that a browser and a native desktop app can both connect to.

- **Now:** the web version is finished first, through the full test on the
  disposable VM. No native client is built yet.
- **What stays on the desk:** every check, decision and authorization lives
  in the desk itself, never only in a page. A later client shows what the
  desk gives it and sends back the owner's choices; it adds no rule and
  removes none.
- **The click, for any client:** an approval is bound to exactly what the
  desk showed that client, and the desk re-checks it when the click
  arrives, as it does for the website.
- **Open until the native client starts:** how such a client signs in to
  the desk and how its connection is protected. The website's sign-in
  relies on the browser, and plain HTTP was accepted for it (DESIGN 14.8).
  A second way in is a security decision for the owner at that time.
