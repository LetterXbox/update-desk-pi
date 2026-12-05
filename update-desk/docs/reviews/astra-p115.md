# GPT-6 Astra review P115: the P114 design answers

- **Review:** GPT-6 Astra, round P115 (2026-11-01), in its own worktree,
  of `git diff bc48a2b..c2f340e`: the answer to P114, a rewrite of DESIGN
  section 14 and PLAN milestone M8.
- **Verdict:** **changes required**. Of the 18 P114 findings, C4, C11, C12,
  C17 and C18 are resolved and the rest partly resolved; 10 new findings
  (P115-C1 to C10). The owner decisions and the designer's additions of
  DESIGN 14.12 were not reopened. No private detail was found.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text unchanged, except that trailing double
spaces (Markdown line breaks) are written as backslashes. Line numbers refer
to `c2f340e`.

---

## Part 1 — Review text (P115)

> **CHANGES REQUIRED**
>
> Reviewed `bc48a2b..c2f340e` at `c2f340e`. The owner’s Q1–Q6 decisions remain fixed. The additions listed in DESIGN 14.12 are not reopened.
>
> | P114 finding | Status | Assessment |
> |---|---|---|
> | C1 Click snapshot | Partly resolved | Revision comparison, idempotency, expiry and SSH-key binding are added. The displayed enrolment/capability revision is not compared at click time; the destination is not explicitly frozen; the stored wrapper hash is not checked before dispatch. Bind and revalidate these inputs. |
> | C2 Discovery execution | Partly resolved | File roots and reviewed argv improve the contract. However, a model-selected executable under an exploration root is still trusted by basename. The acknowledged limitation does not prevent pre-Update mutations. Require independently trusted executable identity or enforced isolation. |
> | C3 Reliability and health | Partly resolved | Typed sections, pins and redirect rejection improve validation. Version-only “health” still passes, and an HTTP port need not belong to the item. Step 4 also lacks a container-image identity branch. Require item-specific operational health and complete the per-kind identity rules. |
> | C4 SSRF | Resolved | Validated-address connections, proxy exclusion, redirect checks and a separate host-health policy address the finding. |
> | C5 Replay, attempts, budgets | Partly resolved | Attempts and adapter limits are reconciled. Stored versions, a body hash and reader output do not capture the enrolment revision and all step 4/7 evidence, such as unit ownership and package availability. Persist those evaluation inputs for replay. |
> | C6 Wrapper boundary | Partly resolved | Signed scope and `--no-remove` substantially improve enforcement. A `.service` suffix and package ownership do not exclude reboot effects; see P115-C1. |
> | C7 Privileged backup | Partly resolved | Signed manifests, protected storage and descriptor access help. Restore-write semantics and protection of user-level recovery material remain incomplete; see P115-C3. |
> | C8 Recovery material | Partly resolved | Retained bytes replace several references, but coverage and executable restore procedures remain incomplete; see P115-C4. |
> | C9 Dispatch and exclusion | Partly resolved | Durable command identity and uncertainty precedence are added. Resource coverage and normal-exit descendant handling remain insufficient; see P115-C5. |
> | C10 Approval lifecycle | Partly resolved | Atomic request consumption and approval transitions help. Root control, negative-status reconciliation and reboot continuation still have gaps; see P115-C2 and C6. |
> | C11 Designer additions | Resolved | The additions are explicitly identified and collected in 14.12. |
> | C12 LAN discovery | Resolved | SSH key exchange, phase deadlines, scope limits, total budgets and enrolment fingerprint comparison address the finding. |
> | C13 Task ordering | Partly resolved | Every M8 task now declares dependencies, with no explicit forward dependency. Shared schemas and the click task are correctly moved earlier. Compatibility before Task 31 remains underspecified; see P115-C7. |
> | C14 Test feasibility | Partly resolved | TLS connector and SSH fixtures improve the plan. Privileged-wrapper fixtures and some negative-test mechanisms remain missing; see P115-C8. |
> | C15 Migration | Partly resolved | Legacy decoding, recovery actions and retained holds are specified. The migration rules overlap and can rewrite completed siblings; see P115-C7. |
> | C16 Acceptance automation | Partly resolved | Environment separation, runtime/fixture Pi separation and deadlines improve it. Scenario expectations still conflict; see P115-C9. |
> | C17 Supersession markers | Resolved | The passages specifically listed in P114 now have supersession or resolution markers. A new README contradiction is identified below. |
> | C18 Token accounting | Resolved | Request deduplication, missing-usage reporting, the per-card allocation and planned-status wording address the finding. |
>
> **P115-C1 — High — Service verbs can still perform an unapproved reboot.**\
> `update-desk/docs/DESIGN.md:5344`, `:5494`
>
> The checker establishes that a unit is a `.service` belonging to the item. That does not establish its effects. A legitimate service can have `SuccessAction=reboot`, `FailureAction=reboot`, or dependencies that initiate shutdown. Starting or restarting it through the ordinary signed `service` verb can therefore reboot without a reboot approval. This is ordinary systemd behavior, independent of hostile package scripts.
>
> **Suggested fix:** Define and validate an allowed service-effect contract, including reboot-triggering properties and relevant dependencies. Revalidate it before dispatch; route reboot-capable operations through the existing reboot approval.
>
> **P115-C2 — High — Root execution lacks a workable status and cancellation interface.**\
> `update-desk/docs/DESIGN.md:5450`, `:5479`, `:5659`
>
> The sudo rule permits the wrapper with **no arguments**, but recovery calls `ud-root status <id>`. No privileged status channel is defined that fits that rule. More critically, timeout and Stop require the desk to kill the command’s process group, but the dedicated account cannot signal root-owned processes, and the wrapper has no cancellation verb or specified internal watchdog.
>
> Consequently, the promised timeout cannot be implemented through the documented interface.
>
> **Suggested fix:** Define status and cancellation within the wrapper protocol, with request-bound process identity and authorization. Have a privileged supervisor enforce execution deadlines and report termination or uncertainty. Specify how this works after SSH disconnects and across process-ID reuse.
>
> **P115-C3 — High — The read-descriptor contract does not define a safe, complete restore.**\
> `update-desk/docs/DESIGN.md:5563`, `:5579`, `:5632`
>
> Section 3.7.0 defines reading, not replacing a filesystem tree. The rewrite does not establish how restore removes newly introduced files, handles type changes, recreates npm/venv symlinks without following them, or safely replaces existing destination entries.
>
> There are two additional contradictions:
>
> - User-level backups and their manifests are writable by the same account running Pi’s commands. Mode 0700 does not protect recovery material from that account.
> - Backup stops a service before copying, yet any backup failure is reported as “nothing on the host has changed.” A copy failure followed by a failed restart leaves a changed host. Restore itself has no corresponding quiescence procedure.
>
> **Suggested fix:** Specify backup and restore as transactions: supported entry types, replacement/deletion semantics, destination validation, protected recovery storage, service quiescence and failure cleanup. Report and quarantine failures that leave service state changed rather than classifying them as untouched.
>
> **P115-C4 — High — Restore coverage does not follow the permitted mutations.**\
> `update-desk/docs/DESIGN.md:5491`, `:5509`, `:5572`, `:5601`
>
> The initial apt backup covers packages from one simulated upgrade. Pi may subsequently refresh apt metadata, choose another upgrade, or invoke `apt-repair`, which configures unrelated pending packages and can install missing dependencies. Recording those effects afterwards does not provide their prior recovery material.
>
> Other per-kind contracts remain incomplete:
>
> - A container image tag and optional compose file do not specify how to recreate the previous running container.
> - A copied Homebrew keg does not restore prefix/`opt` links or changed dependency state.
> - “Other kinds put the copy back” does not define these operations.
> - Apt restore lacks a concrete downgrade/dependency procedure and handling for packages that were previously absent.
>
> **Suggested fix:** Before each mutation or fix, establish that its actual effect set is covered by retained recovery material and resource holds. Define executable restore procedures for each supported kind. Unsupported effects should fail before mutation or receive the applicable new approval.
>
> **P115-C5 — High — Snapshot resources do not bound arbitrary account commands.**\
> `update-desk/docs/DESIGN.md:5524`, `:5550`, `:5646`
>
> `ud_host_run` permits arbitrary commands as the owning account, but locks cover only the declared item resources. A normal fix can change another package, venv or directory accessible to that account while another batch holds it. One-command-at-a-time admission applies only within an item.
>
> Also, descendant checking is specified only for timeout and Stop. An ordinary shell can launch a background child and exit successfully; its exit file then exists while mutation continues. This does not require the explicitly acknowledged escape into a new session.
>
> **Suggested fix:** Use conservative host/account exclusion where command effects cannot be bounded, or enforce an execution scope that matches the acquired resources. Check remaining processes on normal completion too, and retain holds while execution may continue.
>
> **P115-C6 — High — Approval reconciliation can declare “not run” prematurely, and reboot completion is unproven.**\
> `update-desk/docs/DESIGN.md:5470`, `:5707`
>
> A wrapper can validate expiry, pause before creating its request file, then resume after the desk has observed *unknown* and declared the expired action “never ran.” The current check-then-create sequence does not make that negative conclusion atomic.
>
> For reboot, answering with the same SSH key does not prove the host rebooted: it may still be answering before shutdown begins. The design also omits the terminal transition when the ten-minute wait expires and how an expected reboot interacts with crash recovery.
>
> **Suggested fix:** Add an atomic close/cancel operation that prevents an unknown request from subsequently starting before reporting *not run*. For reboot, persist the prior boot identity and require a changed boot identity before verification. Define timeout and crash-recovery transitions that retain host exclusion and uncertainty.
>
> **P115-C7 — Medium — Compatibility and migration rules do not yet preserve the old path.**\
> `update-desk/docs/PLAN.md:2728`, `:2797`, `:3009`
>
> Task 25 unconditionally changes suggestion acceptance and sends hand-edited cards through the new mandatory machine sections. Only the new Update control is feature-gated. No compatibility rule explains how existing cards remain editable and usable through the old renderer until Task 31.
>
> Task 31 then selects nonterminal **batches**, but its item rules are not restricted to nonterminal **items**. A completed, dispatched sibling can become *needs decision*. A claimed-but-undispatched item matches both “never dispatched” and “claimed,” yielding conflicting outcomes.
>
> **Suggested fix:** Define versioned card handling or gate the new acceptance path until cutover. Add an explicit migration table keyed by item state and dispatch evidence, preserve terminal siblings unchanged, and make the cases mutually exclusive. Test partially completed batches and claimed-but-undispatched items.
>
> **P115-C8 — Medium — Several named tests still lack fixtures capable of exercising their contracts.**\
> `update-desk/docs/PLAN.md:2839`, `:2870`, `:2886`
>
> Unprivileged temp-directory stubs cannot satisfy the wrapper’s requirement that executables and every ancestor be root-owned and not group/other-writable. A conventional temporary directory beneath `/tmp` also violates the ancestor rule. No privileged namespace or separate test-policy mechanism is specified.
>
> An ordinary `sshd` fixture does not itself provide controllable slow-banner and slow-key-exchange behavior. Finally, Task 32’s successful package upgrades do not establish the promised real-apt removal refusal or collateral-repair behavior.
>
> **Suggested fix:** Specify an isolated privileged fixture for filesystem/ownership semantics, with explicit prerequisites and reporting; a delay-injecting SSH fixture or proxy; and real apt negative scenarios for removal refusal and repair collateral. Keep stub argv tests clearly separate.
>
> **P115-C9 — Medium — Task 32’s pass conditions and execution order conflict.**\
> `update-desk/docs/PLAN.md:3118`, `:3123`, `:3130`
>
> The scenario waits for the batch before declining approvals, although a pending approval can prevent completion. Its outside check requires **every selected item** to reach the target, while the selected failure fixture must return to 1.0 below its 1.1 target. If the failure case is intended as a separate batch, that batch is not specified.
>
> “At least one fix attempt” is also model-dependent: Pi can request an approval immediately, after which decline directly initiates restore. The claim that no wrapper verb writes a file outside restore is false—apt and npm do so.
>
> **Suggested fix:** Separate success, exclusion and expected-restore outcomes explicitly. Handle approvals concurrently with batch observation. Specify a distinct failure batch or an expected-outcome map, and test fix-count transitions with the scripted client rather than requiring unpredictable model behavior. State the failure fixture’s actual package/script constraints.
>
> The external environment-file and report locations appropriately keep private bindings outside Git.
>
> **P115-C10 — Low — The README newly says every root action needs another approval.**\
> `update-desk/README.md:23`
>
> “Rebooting a host, removing a package, or any other root action” contradicts ordinary signed wrapper actions proceeding under the initial Update click.
>
> **Suggested fix:** Say “rebooting, removing packages, or running a root command outside the wrapper’s ordinary verbs.”
>
> No private hostnames, addresses, VM/hypervisor identifiers, personal account names, credentials, thread IDs or environment-specific absolute paths were found in the diff or new P114 review record. `git diff --check` passed.
>
> **This review was read-only, with no network requests. No files were created or edited, and no commits were made.**

---

## Part 2 — Responses (Opus 5.5)

All findings are accepted. The partly resolved P114 rows are answered by
the new findings they point to, and by the P114 remainders below.

**P114 remainders**

| Row | Response | Where |
|---|---|---|
| C1 | The form carries the host's enrolment revision (destination, accounts, host key, capability record) and the click compares it. The snapshot freezes the destination address and port. Before an item starts, the desk compares the wrapper's SHA-256 with the snapshot. | DESIGN 14.1 items 3 to 6 |
| C2 | A card can no longer supply an executable path. `registry_version` uses the fixed `PATH` only, and the file and every directory above it must be root-owned and not group- or other-writable, so no account can plant it. User-prefix programs are read with `file_version`. | DESIGN 14.2 step 2 |
| C3 | An item that runs a service must have a `unit` health check; *version only* is allowed only for items with no service, and the row says so. An HTTP check needs the unit, and its port must be listened on by a process in the unit's control group. Step 4 gains the container image identity. | DESIGN 14.2 table, steps 4 and 7; 14.5 step 4 |
| C5 | The stored result holds the enrolment revision and every host fact steps 4 and 7 consulted. | DESIGN 14.2 |
| C6 to C10, C13 to C16 | Answered by P115-C1 to C9. | below |

**New findings**

| Finding | Response | Where |
|---|---|---|
| P115-C1 Service reboot | Step 7 reads `SuccessAction`, `FailureAction`, `StartLimitAction` and `JobTimeoutAction`, and follows `Requires`, `Wants`, `BindsTo`, `OnFailure` and `OnSuccess` transitively to the reboot, poweroff, halt and kexec targets, for the health unit and every unit the item's packages ship. A unit with any such effect makes the card *monitor only* (a designer's addition, in 14.12); routing it through the reboot approval was not chosen, because an apt upgrade restarts the unit itself. The wrapper repeats the check before every `service` call. | DESIGN 14.2 step 7, 14.4, 14.12 |
| P115-C2 Root status and cancel | Everything travels on stdin as signed `act`, `status` and `cancel` messages, which fits the no-argument sudo rule. Root actions run as `ud-req-<id>.service` transient units with `RuntimeMaxSec` and `KillMode=control-group`: systemd enforces the deadline and kills the whole control group, the unit name is the identity (no process ids), and the action survives SSH loss. `cancel` stops the unit. The wrapper therefore requires systemd; hosts without it have no root items. | DESIGN 14.4 |
| P115-C3 Restore semantics | Supported entries are files, directories and symlinks (stored as text, never followed); other types fail the backup before any change. Restore replaces each whole entry: write a sibling copy through the parent's descriptor, swap with `renameat2(RENAME_EXCHANGE)` or rename aside, keep the replaced entry until the item ends. Added files vanish, type changes are undone, a symlinked or missing parent fails the restore. User-level copies are kept in the desk's own state, not on the host. A failed restart after a stopped-unit backup is *backup failed, service not restarted*, quarantined and reported. Restore stops and starts the health unit. | DESIGN 14.5 *Backups*, *Restore*, step 2 |
| P115-C4 Coverage | New *Coverage* rule: before signing any mutating root verb, the desk compares its effect set (`apt-plan`) with the covered set, extends the backup first, or refuses. `apt-upgrade` re-simulates and stops if the set changed. `apt-repair` is allowed only within the covered set, else only as an approved `exec`. Per-kind restore procedures are now defined: apt (`dpkg -i` of kept `.deb` files, removing only packages the run installed, version check), npm, pip, brew (relink old kegs of the dry-run set), container (compose file plus backup image tag, `compose-up`; hand-started containers are monitor only), and install roots. Account changes cannot be gated; a before-and-after inventory reports *changed beyond the backup*, stated as an honest limit. | DESIGN 14.4, 14.5 |
| P115-C5 Account commands | Locks are coarse: every item holds its host and account across all batches. Account commands run as transient user units (lingering is enabled by the install command), so background children are killed when the main process exits; a command counts as finished only when its unit is gone. Without systemd, the session check runs on every completion; a new session's escape stays an honest limit there. | DESIGN 14.5 *Locks*, *Commands* |
| P115-C6 Approval and reboot | *Unknown* never means *not run*: the desk sends `cancel`, which claims the id with `O_CREAT|O_EXCL` so a paused `act` can never start. Reboot records the boot id first and requires the snapshot host key and a changed boot id; timeout makes the item *uncertain* with its locks; a desk restart during an expected reboot re-reads the boot id. | DESIGN 14.4, 14.6 |
| P115-C7 Compatibility and migration | Everything new is behind `--pi-updates`, including checker acceptance and hand edits. Cards are versioned: version 1 keeps owner acceptance and the old renderer until Task 31. The migration is a table keyed by item state and dispatch evidence, evaluated first match: terminal and `needs_decision` items are unchanged, any item with a dispatch row needs a decision, then verifying, then everything else. Tests cover partial batches and claimed items with and without dispatch. | PLAN M8 header, Tasks 24b, 25, 31 |
| P115-C8 Test fixtures | Two new test kinds: `root-ns` (a user and mount namespace where the test is uid 0, with tmpfs over the wrapper's fixed paths) and `vm` (Task 32's new wrapper stage on real systemd and apt, with a per-run test key). A loopback delay proxy in front of the `sshd` fixture. Real apt removal refusal, repair outside the covered set, and apt restore run in the vm stage, and a `udpi-demo-conflict` fixture exercises refusal end to end. | PLAN Test rule, Tasks 26, 27, 32 |
| P115-C9 Task 32 outcomes | Each fixture has an expected outcome (*updated*, *left out*, *restored*, *refused*), checked separately. Approvals are declined while the batch runs. The failure case no longer requires a fix attempt (Task 28's scripted tests cover fix counts). The false claim is corrected: apt installs only package files and `restore` writes only backed-up paths; the fixture's file belongs to no package. | PLAN Task 32 |
| P115-C10 README | Now reads: rebooting, removing a package, or running a root command outside the wrapper's ordinary actions. | README |

### Verification

Documentation only. Every replaced passage was matched exactly by script
before writing. A search of the changed files found no private host names,
addresses, account names, thread ids or local paths.
