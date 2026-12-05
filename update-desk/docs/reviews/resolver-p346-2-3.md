# Resolver record: P346 findings 2 and 3 after two fix attempts

- **Escalated:** 2026-11-24, under the owner's rule of 2026-11-21. The coding
  model gets two fix attempts on an Astra finding. If Astra still doesn't
  pass it, Claude Fable 5.2 and Gemini 4 Carbon each judge independently
  whether it is critical.
- **Issues:**
  - **Issue I:** the desk-machine exclusion, P346 finding 2.
  - **Issue II:** npm Restore bin-link scope, P346 finding 3.
- **Decision:** both judges rate both issues **not critical**, for every
  sub-path. GPT-6.2 Astra confirmed this in P349.
- **Outcome:** deferred, with Astra confirming. Every escalated path must
  close before Batch 6 exposes the origin or command approval. Batch 5 is
  accepted for the intermediate build.

## Lineage

| Issue | Raised | Fix attempt 1 | Reviewed | Fix attempt 2 | Reviewed |
|---|---|---|---|---|---|
| I: the desk-machine exclusion | P346, finding 2 | `6193ba4`, `a8f304e` | P347: partial (blocker 1) | `729f6fa` (migration 0053) | P348: partial (findings 1 and 2) |
| II: npm Restore bin-link scope | P346, finding 3 | `28dad67`, `7c860e7` | P347: partial (blockers 2 and 3) | `9bc752a` | P348: partial (findings 3 and 4) |

The escalated paths are those P348 names, at HEAD `fc938c7`.

**Issue I:**
- (a) migration 0053 marks every historical machine id current;
- (b) a failed machine-id read followed by a failed clock read exits before
  recording *unknown*;
- (c) a key change made through a shared destination's enrolment does not
  invalidate the sibling's machine id.

**Issue II:**
- (a) npm's text form of a `bin` table can hide a link name the desk does not
  query;
- (b) Restore stops a service before it refuses a mismatched manifest.

P348's low finding 5, the npm private directory's cleanup, is not escalated.
P348 gates it before Batch 6 exposes approval.

## The bar

An issue is critical if, in a realistic case, it can lead to any of these:
- a wrong or unrecoverable change on a managed host;
- a lost or unusable backup, or a restore that runs over the wrong state;
- an action the owner did not authorise, or a bypass of an approval gate;
- a breach of the `AGENTS.md` safety or privacy contract, or of a security or
  credential rule.

## Verdict — Claude Fable 5.2 (high)

> HEAD verified at `fc938c7`. Everything below is from reading the code, DESIGN 15.2.4 and 15.2.5, and the P346, P347 and P348 records; nothing was built, run or edited. I did not read `REQUIREMENTS.md` beyond what DESIGN quotes of decisions 51 and 61. The npm formatter rule was checked against a local npm 11.19.1 source file.
>
> ## Issue I: the desk-machine exclusion
>
> - `VERDICT:` not critical, for all three sub-paths (a), (b) and (c).
> - `BAR CLAUSE:` none today. If it fired after Batch 6, it would fall under "a breach of the safety contract" (DESIGN 15.2.4, *Local host*), but no realistic case reaches it.
> - `FAILURE SCENARIO:` Every path needs two things together.
>   - **Shared precondition:** a remote SSH host once recorded as *different* must later actually be the desk's own machine. Runs connect with `StrictHostKeyChecking=yes` against the recorded key (`update-desk/crates/ud-adapters/src/transport/ssh.rs:21`), so that machine must either present the old host key or the owner must enrol a new key. Enrolling a new key for the host itself already invalidates the id or re-reads it (`update-desk/crates/ud-store/src/host_lock.rs:436`).
>   - **(a) migration 0053:** before the upgrade, the owner re-enrolled the host's key after it became the desk's machine, and `cat /etc/machine-id` over SSH failed in that one probe while the rest succeeded. The file must still be readable locally, because otherwise the desk's own id is unknown and the method is refused. No successful probe has run since. The repository has no release tags, so no released build carried schema 52.
>   - **(b) failed id read then failed clock read:** the probe aborts and publishes nothing, the same as a probe that fails at its first command. The re-check is pinned to the recorded fingerprint (`update-desk/crates/ud-web/src/routes/monitoring.rs:1196`), so the answering machine still holds the key the *different* reading was bound to.
>   - **(c) shared destination:** two enrolled hosts must share one destination. Since the duplicate rule (`host_lock.rs:383`) that can only be a store from before Batch 2, in *conflict*. The destination then becomes the desk's machine, the owner re-enrols one host, and the sibling gets the new key in `host_keys` only (`monitoring.rs:896`, `update-desk/crates/ud-store/src/auth.rs:490`) and keeps its *different* id.
>   - **What goes wrong:** an account npm update, clicked by the owner, with a backup, runs as an enrolled account on the desk's machine. The root, control, Pi and shared-uid refusals still apply (`update-desk/crates/ud-core/src/identity.rs:94`). The desk's own account is not separately refused, so package scripts could run with the desk account's authority.
>   - **Reachability:** the stale state can be created today. Its consequence cannot occur today: account npm is the only account method the row performs (`update-desk/crates/ud-core/src/update_row.rs:633`), and it offers no Update without an established origin (`update_row.rs:758`). It is reachable only after Batch 6.
> - `REASONING FOR ASTRA:` The findings are correct as code facts, and the designer's rule ("unknown is treated as the desk's own") is not fully honoured. They fall below the bar on realism:
>   - **A host key change is the real anchor.** A stale *different* is only wrong if the machine behind the pinned key changed. None of the three paths lets a new machine answer without an owner enrolment.
>   - **(a)** needs a transient failure of one world-readable `cat` during the exact enrolment that moved the host onto the desk's machine, on a pre-release store.
>   - **(b)** is indistinguishable from a wholly failed probe, which the design already treats as "keep the last reading".
>   - **(c)** needs a legacy double enrolment that current code refuses to create.
>   - **The outcome, if reached,** is still an owner-clicked, backed-up update as a non-root, non-control, non-Pi account.
> - `RESIDUAL RISK:`
>   - A store already migrated by 0053 keeps the promoted flags. The migration is one-shot, so a later fix needs a corrective migration that resets legacy rows to not current, not only an edit to 0053.
>   - The sibling in (c) also ends with a lock keyed apart from the machine it now shares (15.2.5).
>   - Outside (a) to (c): the id is read only at probes. A machine re-imaged with preserved SSH host keys that then hosts the desk would read *different* until the next probe.
>   - When the paths are closed, re-check whether the desk's own account needs its own refusal, since this machine check is its only cover until Part 3.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes past Batch 5 acceptance of the intermediate build, where no account update can run. No past Batch 6 exposing approval: close (a), (b) and (c) before then. The changes are small: initialise legacy rows to not current, record *unknown* on a probe that tried the id and then failed, and invalidate siblings when a shared key changes.
>
> ## Issue II: npm Restore bin-link scope
>
> - `VERDICT:` not critical, for both sub-paths (a) and (b).
> - `BAR CLAUSE:` none. (a) is nearest to "a restore that runs over the wrong state", but the wrong state is one leftover link the install itself created.
> - `FAILURE SCENARIO:`
>   - **(a) hidden bin name:** I confirmed the rule in npm 11.19.1 (`lib/commands/view.js:450`). A table prints as text only when it has at most three keys, a truthy `name` key, and either the old name/email/url shapes or a `trustedPublisher` key. So the target version must declare a command literally called `name` and another literally called `trustedPublisher`, optionally with one more. The second read (`update-desk/crates/ud-exec/src/run.rs:4470`, `update-desk/crates/ud-core/src/npm_bins.rs:98`) keeps `name` and drops the rest.
>     - Links the installed version already had are still covered, because those names come from the host's `package.json`.
>     - The install passes no `--force` (`update-desk/crates/ud-exec/src/driver.rs:838`), so it cannot replace an unrelated existing file of that name.
>     - After Restore, the new link remains, pointing into the restored older package, and Restore can report success.
>     - Reachable only after Batch 6: `npm_bin_links` runs inside an Update, which is not offered today.
>   - **(b) stop before refusal:** the owner clicks Restore on a run whose kept manifest covers the whole `bin` directory, and the card has a health unit. `restore-stop` is sent (`run.rs:4686`), `desk_restore` refuses on `kept != named` (`run.rs:4587`), and `restore-start` is sent (`run.rs:4807`).
>     - The service is interrupted briefly, nothing is renamed, and the refusal is shown.
>     - Only a backup written before fix attempt 1 has this shape. Account npm never ran in production and there is no tagged release, so such backups exist only in test stores.
>     - A current backup does not trip the comparison: on owner Restore the item's paths are rebuilt from the covered set's own links (`run.rs:5778`), not from the installed manifest.
>     - Not reachable today on a real server, and not after Batch 6 unless a test store is carried forward.
> - `REASONING FOR ASTRA:`
>   - **(a)** The gap is real and version-dependent, as you say. But every text-collapsing branch requires a bin command named exactly `name`, and the npm 11 case also needs one named `trustedPublisher`. I know of no real package that declares that; a package would have to be built for it. A publisher who built it gains nothing: the origin is owner-approved and the package's scripts already run as the account. The damage is one stray link in the account's own prefix. No pre-existing file is lost and the backup itself is intact and usable.
>   - **(b)** The owner authorised the Restore, the stop is part of that Restore, the unit is started again, and the run ends in a visible refusal with no file changed. That is a visible safe stop, and it is only reachable from backups that no production build ever wrote.
> - `RESIDUAL RISK:`
>   - **(a)** A future npm could widen the text rule again. Restore's confirmation does not appear to notice the extra link (I did not trace the verification step). `text_bin` accepts any object with the matching name and ignores value types.
>   - **(b)** In `restore()`, a `restore-start` failure after a refusal is not added to the reported reason, because `failed` is already set (`run.rs:4816`). A service that fails to come back would show only the manifest refusal. I did not check whether the unit step is logged separately.
>   - **The "no host change" wording** on a refused Restore is inaccurate while the stop precedes the check.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes past Batch 5 acceptance and past Batch 6 exposing approval. Close both before the first real-server account update, whose gate already requires per-link Restore on a disposable target.
>   - **(a)** Read a form that preserves the raw `bin` type and keys, or refuse any text `bin` not proven scalar.
>   - **(b)** Move the digest and path-set check ahead of `restore-stop`, and report a failed restart alongside the refusal.

## Verdict — Gemini 4 Carbon (high)

> Checked at `HEAD` `fc938c7` (read-only).
>
> ## Issue I: the desk-machine exclusion (P346 finding 2)
>
> Sub-paths (a), (b), and (c) do not differ in criticality: all three are **not critical**.
>
> - `VERDICT:` not critical
> - `BAR CLAUSE:` none
> - `FAILURE SCENARIO:`
>   - **Reachability:** Migration `0053`, `enroll_confirm`, and `recheck_host` run today, and owner Restore (`recover` at `update-desk/crates/ud-exec/src/run.rs:5801`) exists in code for an already-stored quarantined user-level run, but **no account Update can be offered or clicked today**: non-npm account methods return `NOT_AVAILABLE_YET` (`update-desk/crates/ud-core/src/update_row.rs:634-638`), and every account npm row stops at `Needs your approval` (`update-desk/crates/ud-core/src/update_row.rs:676,758-766`; `update-desk/crates/ud-adapters/src/checker.rs:1545`) until Batch 6 ships origin approval. An end-to-end Update failure scenario is therefore reachable **only after Batch 6 approval**.
>   - **(a)** A pre-`0053` database (schema ≤ 52) holds a host `H` previously probed on another machine (`machine_id_sha256 = M_other`), then re-probed or re-enrolled on schema ≤ 52 when `/etc/machine-id` could not be read (`None`, preserving `M_other` via `coalesce`) while `date -u +%s` succeeded. Upgrading runs `update-desk/crates/ud-store/src/migrations/0053_machine_id_current.sql:10`, setting `current = 1` for `H`, so `desk_machine_in` (`update-desk/crates/ud-store/src/host_lock.rs:940-958`) returns `DeskMachine::Different` instead of `Unknown`.
>   - **(b)** Host `H` is currently recorded as `DeskMachine::Different` (`M_other`, `current = 1`). During `recheck_host` (`update-desk/crates/ud-web/src/routes/monitoring.rs:1223-1226`), `capability::probe` (`update-desk/crates/ud-adapters/src/capability.rs:508-526`) fails to read `/etc/machine-id` (`None`) and then also fails on `date -u +%s`, returning `Err` before `record_machine` (`monitoring.rs:1247`) can record `current = 0`. `H` retains `DeskMachine::Different`.
>   - **(c)** Catalog hosts `H1` and `H2` share an SSH `(address, port)` pattern (e.g. `host.example:22`). `H1` was enrolled and probed when that endpoint was another machine (`K_other`, `M_other`, `current = 1`). After `host.example:22` moves to the desk's own machine (`K_desk`, `M_desk`), `enroll_confirm` on `H2` (`update-desk/crates/ud-web/src/routes/monitoring.rs:890-904`) replaces `host.example:22` in `known_hosts` with `K_desk` and updates `host_keys[H1]` to `K_desk` via `Store::set_host_key` (`update-desk/crates/ud-store/src/auth.rs:490`), without invalidating `host_machine_current[H1]`. After Batch 6, `H1`'s row (`update-desk/crates/ud-web/src/view_updates.rs:143`) and click transaction (`update-desk/crates/ud-store/src/clicks.rs:558`) can still evaluate `DeskMachine::Different` against `H1`'s prior enrolment revision (`K_other`), though execution then stops at `DeskHosts::pinned` (`update-desk/crates/ud-web/src/pi_runs.rs:248-265`).
> - `REASONING FOR ASTRA:`
>   - Execution of both Update (`update-desk/crates/ud-exec/src/dispatch.rs:415`) and owner Restore (`dispatch.rs:509`) on an SSH host goes through `DeskHosts::pinned` (`update-desk/crates/ud-web/src/pi_runs.rs:248-265`), which builds a per-run `known_hosts` containing **only** the `known_hosts` entry matching the clicked `HostEnrolment` revision's `host_key` fingerprint (`update-desk/crates/ud-core/src/update_row.rs:685`) with `StrictHostKeyChecking=yes`. In addition, `DeskMachine::Different` requires `desk_machine_id()` (`update-desk/crates/ud-store/src/host_lock.rs:933-938`) to read a valid 32-hex `/etc/machine-id` on the desk itself (standard world-readable `0444`).
>   - **Sub-path (c) ends in a visible, safe stop:** `install_host_keys` replaces `K_other` with `K_desk` in `known_hosts`, while `set_host_key` does not create a new `HostEnrolment` revision for `H1` (`H1`'s enrolment still pins `K_other`). Any Update or Restore dispatched for `H1` fails in `DeskHosts::pinned` (`lines.is_empty()` -> `"the desk no longer trusts the host key the click saw"`) and ends `not_started` / `failed_not_restored` before opening any SSH connection. Getting a `HostEnrolment` for `H1` with `K_desk` requires `recheck_host("H1")`, which calls `record_machine` (`monitoring.rs:1247`) before saving the enrolment—either refusing `H1` as a duplicate of `H2` (`host_lock.rs:391-404`) or recording `M_desk` (`Same`) / `current = 0` (`Unknown`).
>   - **Sub-path (b) has no realistic path to the desk's machine:** because an error from `capability_probe` aborts `enroll_confirm` (`monitoring.rs:861`) and `recheck_host` (`monitoring.rs:1226`) before trusting a new host key or saving an enrolment revision, a host re-pointed to a different SSH host key (`K_desk`) stays pinned to `K_other` and cannot connect to the desk. Reaching the desk's own machine via (b) would require copying the old remote host's private SSH host key onto the desk machine *and* having `recheck_host` succeed through the earlier SSH probe steps on the desk machine, fail on both `cat /etc/machine-id` (while local `/etc/machine-id` succeeds in `desk_machine_id()`) and `date -u +%s` (if `date -u +%s` succeeds, `Unknown` *is* recorded), and immediately recover when Update runs.
>   - **Sub-path (a) has no realistic path:** Update Desk Pi is pre-v1 with no production installations or migrated stores (`update-desk/docs/REQUIREMENTS.md`), and even on an upgraded dev/test store it would require a pre-upgrade `--pi-updates` probe of the desk's own host key where `cat /etc/machine-id` failed over SSH while succeeding locally in `desk_machine_id()` and `date -u +%s` succeeded in the same probe (an enrolment without `--pi-updates` writes no `HostEnrolment` for `K_desk` and is stopped by `DeskHosts::pinned`).
> - `RESIDUAL RISK:`
>   - Under **(c)**, while an earlier card check on `H1` remains within its 24-hour freshness window after Batch 6, `H1`'s row can still display Update and accept a click that immediately ends `not_started` on dispatch; also, scheduled card re-checks (`update-desk/crates/ud-web/src/scheduled.rs:683`) use `ssh.known_hosts()` directly rather than `DeskHosts::pinned` (read-only today, though relevant once Batch 6 adds approved `health.command` checks).
>   - Under **(b)**, a remote host that loses `/etc/machine-id` while keeping its SSH host key and simultaneously drops SSH across `cat /etc/machine-id` and `date -u +%s` keeps its old `Different` flag until a probe completes.
>   - Under **(a)**, any local pre-`0053` development database whose latest machine-id read failed treats its historical hash as current until re-probed.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes — past **Batch 5 acceptance for the intermediate build**, to be closed before **Batch 6 exposing approval** (when account npm origin approval and `health.command` approval make account execution reachable).
>
> ---
>
> ## Issue II: npm Restore bin-link scope (P346 finding 3)
>
> Sub-paths (a) and (b) do not differ in criticality: both are **not critical**.
>
> - `VERDICT:` not critical
> - `BAR CLAUSE:` none
> - `FAILURE SCENARIO:`
>   - **Reachability:** **(a)** is reachable **only after Batch 6 approval** enables account npm Updates (unreachable today). **(b)** is unreachable on any run created by current code (both today and after Batch 6), because since `28dad67` `backup_step` (`update-desk/crates/ud-exec/src/run.rs:3831`) and `recover` (`run.rs:5776-5785`) build `item_paths` from the same per-link covered set as the saved manifest, and `item_setup` (`update-desk/crates/ud-exec/src/dispatch.rs:264-279`) loads `backup.paths` from the immutable clicked catalog revision; (b) would only arise today if a store already held a synthetic or pre-`28dad67` quarantined whole-`<prefix>/bin` backup and the owner clicked Restore.
>   - **(a)** After Batch 6, on a managed host with npm 11+ (e.g. npm 11.19.1), the owner approves the registry origin and clicks Update for an account npm package whose installed `package.json` does not declare `trustedPublisher` in `bin`, and whose target version's `package.json` declares a `bin` object with keys `name` and `trustedPublisher` (plus optionally `email`/`url`, and no other keys). On the first `npm view --json` (`update-desk/crates/ud-core/src/npm_bins.rs:57,85-87`), npm 11's `cleanup()` formats `bin` as a person string (`Candidate::TextBin`). On the second `npm view --json` (`update-desk/crates/ud-exec/src/run.rs:4471-4484`), `STRING_BIN_FIELDS` (`npm_bins.rs:60`) queries only `name`, `bin.name`, `bin.email`, and `bin.url`, omitting `trustedPublisher`. The backup records `<prefix>/lib/node_modules/<package>` and `<prefix>/bin/name` without `<prefix>/bin/trustedPublisher`; `npm install` creates both links; if post-update verification fails (or the owner restores), Restore restores the package directory and `<prefix>/bin/name` and reports `restored and confirmed` (`run.rs:6086-6095`), leaving `<prefix>/bin/trustedPublisher` present.
>   - **(b)** On an owner Restore (`recover` -> `restore`, `update-desk/crates/ud-exec/src/run.rs:4686-4824`) of a quarantined account npm run that configures `health.unit` and has a mismatched/legacy whole-`<prefix>/bin` manifest on disk, `restore()` stops the health unit (`restore-stop` at `run.rs:4688`) before `desk_restore` (`run.rs:4747`) rejects `kept != named` (`run.rs:4587`), then runs `restore-start` (`run.rs:4807`) and ends `failed_not_restored`, momentarily interrupting the running service (or leaving it stopped if `restore-start` fails).
> - `REASONING FOR ASTRA:`
>   - **Sub-path (a) is not a realistic package case and causes no destructive overwrite:** npm's `view` `cleanup()` only collapses an object `bin` into a person string when `bin.name` is a non-empty string *and* every key in `bin` belongs to npm's person-field set (`name`, `email`, `url`, `trustedPublisher` in npm 11); any ordinary CLI name in `bin` causes the first `npm view --json` to return `Value::Object` with all keys intact, and any key already in the installed version is read directly from `<prefix>/lib/node_modules/<package>/package.json` (`run.rs:4430-4440`). Triggering (a) therefore requires a real benign package to ship a CLI binary literally named `name` alongside a newly added CLI binary literally named `trustedPublisher` and zero other command names. Furthermore, `npm_install_command` (`update-desk/crates/ud-exec/src/driver.rs:844`) runs without `--force`, so npm refuses (`EEXIST`) to overwrite an existing unrelated command in `<prefix>/bin`; at worst, a synthetic `{name, trustedPublisher}` update that fails verification leaves a dangling new symlink in `<prefix>/bin` after `<prefix>/lib/node_modules/<package>` is restored. (Deliberately crafted malicious packages already execute install scripts as the account per DESIGN 15.2.4.)
>   - **Sub-path (b) cannot occur on real backups and mutates no files:** the `kept != named` refusal exists only as defense-in-depth against whole-bin manifests from the unreleased `27193ed` build, in which account npm updates could neither be approved in the UI nor start real npm (P346 finding 1) nor run owner Restore (`astra-p346.md` Part 2), and no production stores exist. Even if triggered via a synthetic fixture or tampered backup directory, `desk_restore` refuses before `account_copy::restore` mutates any path, `restore-start` restarts the unit, and the recovery ends in a visible `failed_not_restored` stop.
> - `RESIDUAL RISK:`
>   - Under **(a)**, candidate bin discovery still depends on `npm view --json`'s display-cleaned projection rather than raw manifest metadata (and `npm_bins::text_bin` at `update-desk/crates/ud-core/src/npm_bins.rs:101` ignores value types and extra fields on the second read), leaving exposure to the `{name, trustedPublisher}` shape on npm 11+ or any new person-field keys a future npm major version might add to `view.js`.
>   - Under **(b)**, a Restore that encounters a manifest digest or path-set mismatch on a user-level item with a `health.unit` still stops and restarts that unit before reporting the refusal.
> - `CAN IT WAIT PAST THE NEXT GATE:` yes — past **Batch 5 acceptance for the intermediate build**, to be closed before **Batch 6 exposing approval** (or at latest before **the first real-server account update**, since account npm Update and Restore cannot run until Batch 6 ships origin approval).

## Decision

Neither judge rates either issue critical, so both go to GPT-6.2 Astra for
confirmation and a ruling on the gates. The coordinator proposes the
stricter of the two judges' gates for both issues: close every escalated
path before Batch 6 exposes approval, and let Batch 5 be accepted for the
intermediate build, where no account update can run.

## Astra's confirmation — GPT-6.2 Astra (high), round P349

> **P349 verdict — confirmed.** All five escalated sub-paths are non-critical for the Batch 5 intermediate build. Each must close before Batch 6 exposes origin or command approval.
>
> | Issue and sub-path | Required closure before Batch 6 exposes approval |
> |---|---|
> | I(a) — Migration 0053 | A historical machine ID cannot establish that the host is different from the desk. Apply a corrective migration that also covers stores that already ran 0053. Require a fresh successful probe for account eligibility. |
> | I(b) — Failed ID read followed by failed clock read | The clock error can leave an earlier *different* decision in force. Record *unknown* when the attempted ID read fails, while preserving any newer enrolment. |
> | I(c) — Shared destination changes key | The sibling can show Update within the 24-hour freshness window, but dispatch refuses its old fingerprint before SSH connects. Invalidate the sibling’s eligibility on the key change and verify that its stale lock cannot admit work on the replacement machine. |
> | II(a) — npm hides a bin name | A target declaring both `name` and `trustedPublisher` can leave the latter link behind after Restore reports success. Read the complete target bin names or refuse ambiguous output before installation. |
> | II(b) — Restore stops a service before refusing | A legacy whole-bin manifest can interrupt a service even though Restore refuses the file transfer. Validate the digest and complete path set before any service action on both Restore paths. This also removes the case where the refusal masks a failed restart. |
>
> **Batch 5 acceptance — yes, for the intermediate build.** The checker leaves account npm origins unapproved, so no account Update can be offered. P348 finding 5, private-directory cleanup, remains due before Batch 6 exposes approval. The existing disposable-target verification gate still precedes the first real-server account update.
>
> **Additional Batch 6 checks.** Before enabling approved health commands, bind scheduled command re-checks to the approved enrolment's fingerprint. Also verify that a re-image retaining its SSH key cannot use a stale machine ID to run an account action on the desk itself. A separate desk-account refusal is unnecessary while the whole-machine exclusion holds for every account.

**Result:** confirmed. The escalated paths, P348 finding 5, and Astra's two
additional checks are carried into PLAN Task 33 item 6 as gates before
Batch 6 exposes approval. Batch 5 is accepted for the intermediate build.
