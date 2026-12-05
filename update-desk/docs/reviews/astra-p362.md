# GPT-6.2 Astra review P362: restart admission and generated drop-ins closed; the archive's architecture partial at Restore

- **Review:** GPT-6.2 Astra, round P362 (2026-12-01), in its own checkout of
  HEAD `787a9e4`. A confirmation round over `db627d7..787a9e4`: the three
  P361 findings at attempt 1, the restart judged first, the recovery
  sentence, and the trials record of the whole run on `93ba5f0`'s build. The
  code was written by Opus 5.5. Code read only; the checks, the without-fix
  runs, the binary hashes and the VM results are as the implementer reported
  them.
- **Verdict:** restart admission and generated drop-ins are closed on
  attempt 1. The archive's architecture (critical) is partial: a Restore of
  an older build's kept set, and a Restore's completion, do not establish
  it. The VM acceptance checkbox is supported on `93ba5f0`'s build.
  Test-machine acceptance waits.

## Part 1 — Review text (P362)

> **P362 verdict at `787a9e4`. Two of the three P361 findings close on attempt 1.** Restart admission and generated drop-in coverage meet their gate. The critical archive finding is **partial**. Fresh backups now bind the archive to the installed architecture, but Restore can still accept a legacy archive for the wrong architecture, and its final check can confirm the wrong architecture at the right version. **Hold normal test-machine acceptance on `93ba5f0`’s build.** The reported VM evidence supports the ticked Stage 1 checkbox for the cases recorded on that build. It does not discharge the Restore finding or authorize a real-server run.
>
> Source references are relative to `update-desk/`.
>
> | Item | Ruling |
> |---|---|
> | 1. Archive architecture | **Partial, critical, attempt 1.** All four fresh sources and `apt-keep` check the archive’s actual identity. Legacy Restore substitutes host compatibility for historical identity. Reused coverage and final Restore confirmation also need the checks described below. |
> | 2. Restart admission | **Closed, attempt 1.** Only a wanted Start or a conflict Stop gains the new absence exception. Weak visits preserve strong visits in either order. Negative evidence survives to dispatch rechecks. |
> | 3. Generated drop-ins | **Closed, attempt 1.** Prefix, template, instance, alias and type-wide scope are represented in live selection. Accept the type-wide post-install refusal cost. |
> | 4. Restart judged first | **Accept the preflight design, with one partial implementation detail.** Both row types use a read-only request scoped to the clicked unit. A successful response carrying no judgment for that unit currently falls through to upgrade. Require the matching typed judgment. |
> | 5. Recovery sentence | **Accept for this gate.** It gives conditional advice for a possibly incomplete package operation and remains truthful after Accept. The owner can re-check after resolving the hold. |
> | 6. Other designer’s calls | **Accept** the identity restriction on absent units, separate bounded accounting for conditional edges, dedicated read action, bounded sampling and preserved recovery advice. **Revise** the legacy architecture inference and the claim that two package reads establish one snapshot. |
> | 7. Documents and deferrals | **Accept** the status retry and single-architecture qualifications and P361’s release deferrals. Revise the archive and preflight descriptions with their fixes. |
> | 8. Template cards and ambiguous origins | **Target-dependent; otherwise first release.** Template failure can leave a system-updated service without a service health check. A selected ambiguous candidate refuses the **whole system click** before a run exists. Explicit exclusion can permit the remaining selection. |
> | 9. VM evidence | **Checkbox supported on the recorded scope.** Twelve services were judged and restarted on each image. The five monitor-only services receive no such credit. |
> | 10. Regressions and gates | **System-package gate held.** Correct archive identity across reuse and Restore, confirm the preflight response handling, and confirm the replacement build. Preserve the existing rollout, incident, container and release gates below. |
>
> ### Archive identity and Restore
>
> The fresh-backup fix addresses the original cache case. Saved and cached candidates are inspected, and every candidate, including a download or rebuild, passes through the same staged-file comparison of package, version and architecture. A mismatch falls through. A successful placement records the architecture and verifies the published hash. `apt-keep` checks the bytes both for an existing entry and before a new save. The reported VM legs demonstrate refusal with only the foreign archive, rebuilt fallback through Restore, and selection of the native archive when both are cached. `crates/ud-root/src/backup.rs:823,845,911,982`, `crates/ud-root/src/store.rs:262,309,454`, `docs/trials/vm-stage1-acceptance.md:400`.
>
> **The legacy exception admits a wrong archive in a case already represented by the regression test.** The test starts with a native package at 1.0, puts an `Architecture: all` archive of the same name and version into an old-format backup, then installs native 1.1. It explicitly expects the archive to pass the usability check. The old installation was native in both branches of the test. Upgrading it removes the evidence that previously made the wrapper reject the `all` archive. This matters for local or vendor packages rebuilt under an unchanged version. Dpkg can install an `all` package on a native host. The archive hash proves those are the kept bytes, and the hook compares the version components of the old and new identities. Neither establishes that the kept bytes have the architecture originally installed. `crates/ud-root/tests/root_ns.rs:23799,23815,23829`, `crates/ud-root/src/backup.rs:1559`, `crates/ud-root/src/verify.rs:501`.
>
> The fallback is broader still. `architecture_of` returns `None` for zero or multiple on-disk instances as well as a different version. The subsequent `instances.iter().any(...)` accepts a matching architecture even from a residual configuration-files record. Conversely, a genuine old foreign archive can fall outside all three accepted categories after the instance disappears. **A compatibility list cannot recover missing history.** For a legacy set, use trustworthy evidence tied to the earlier installation if available. Otherwise preserve the backup and visibly refuse automatic Restore before mutation. That may require manual recovery of a genuine set. An automatic *restored and confirmed* claim requires stronger evidence. `crates/ud-root/src/units/dpkg.rs:167`, `crates/ud-root/src/backup.rs:1566`.
>
> **New manifests also need an architecture-aware completion check.** For a package at the kept version, `restore_effects` skips the install. `verify_restored` then checks version, dpkg status, triggers and audit. Neither compares the installed architecture to the manifest. An operator repairing a held host can install a different same-name, same-version build before selecting Restore. A settled package and clean audit can then produce a successful empty Restore while that different build remains installed. The empty-plan branch takes the frontend lock, so the comparison belongs there as well as after an actual Restore. `crates/ud-root/src/step.rs:1846,2005,2066`, `crates/ud-root/src/verify.rs:148`.
>
> The second `dpkg-query` is a separate observation. A unique on-disk instance at the first read’s version catches an intervening version change for a newly kept installed package. The backup lock serializes desk backup operations, not another package frontend. A same-version architecture replacement is invisible to that version join. The `Prior::Absent` branch does not cross-check the second observation at all. Read architecture with the status used to classify the package, or establish equivalent consistency under the package lock. Preserve the prior identity when comparing the state on which a later mutation relies. `crates/ud-root/src/backup.rs:1061,1071,1178`.
>
> Finally, `still_kept` is effective **when called**. It verifies the hash and archive fields, and an extension checks every legacy entry. The normal signer asks for a backup of *missing* packages. If an existing covered set already contains the entire effect set, that path makes no extension call. A persisted covered name and version do not themselves attest that a legacy archive passed the new check. Confirm migration or refusal through the normal dispatch path, including a completely covered set. For attempt 2, exercise that route, the known-wrong legacy `all` case after upgrade, and a same-version architecture mismatch at empty Restore. `crates/ud-root/src/backup.rs:1028,1063`, `crates/ud-adapters/src/root.rs:705`, `crates/ud-exec/src/run.rs:2160`.
>
> ### Restart admission, preflight and generated units
>
> The admission table is implemented by originating edge. `Wants` and the two conflict relations retain distinct effects until the target is observed. A loaded target returns to the ordinary Start or Stop path. An absent target must be fresh, complete, exactly `not-found`, inactive, job-free and its own unambiguous identity. Requested and returned protected names, bare templates, unsafe actions or hook modes, devices and following relationships refuse. `Requires`, `BindsTo`, `Requisite`, propagation, activation and hooks retain their strong paths. `Upholds` retains both Start and independent Lifecycle. Release keeps the previous `StopWhenUnneeded=no` treatment. Conditional edges and resolved effects are independently bounded. `crates/ud-root/src/service.rs:74,140,183,214,277,290`.
>
> The walk also detects a present alias contradicting an absence. Every retained view is reread, including under the frontend lock for guarded dispatch, and the queued-job timeout guard runs again. PID 1 can still change after the last observation. I found no new route through P186–P190’s reboot, shutdown or isolate guards. The fixture tests parse the captured views and call the production walk. They verify the expected missing nodes were visited and that masking each one changes the verdict to refusal. Separate tests cover strong and weak orderings and aliases. This is graph evidence for SSH and chrony, distinct from a VM restart of those services. `crates/ud-root/src/service.rs:340,376,463,488,746,1220,1374`.
>
> `restart-check` makes no service change and submits no service job. The system signer admits only a frozen restart unit. The individual signer requires the run and its root health unit. Both drivers ask after planning and before upgrade. A real restart still performs its own walk, queued-job checks and applicable locked comparison. Preflight omits the outside queued-job guard, so *allowed* describes the observed graph only. `crates/ud-adapters/src/root.rs:1846,1865`, `crates/ud-root/src/service.rs:626,1033`, `crates/ud-exec/src/driver.rs:594,766`.
>
> Two matching firm failures, no differing firm failure and no successful walk yield *refused*. A stale or unanswered attempt contributes no firm evidence. Two different persistent faults encountered first in different orders can therefore yield *unknown* and permit unpack. A repeatedly malformed view can produce a refusal, and a stable pre-update refusal can persist across clicks even where the new package would repair the graph. Accept those limits for an advisory check. A fresh click samples again, and dispatch retains authority over the actual restart. The reported trials show refusal before either kind of upgrade and success after the owner corrected the dependency. `crates/ud-root/src/service.rs:203,361,578,626`, `docs/trials/vm-stage1-acceptance.md:437`.
>
> There is one concrete difference between an explicit *unknown* and receiving no applicable answer. `restarts_refused` filters a finished response by unit and then examines its optional refusal. A missing judgment, a service-status response, or a judgment for another unit consequently permits upgrade. A correctly functioning wrapper emits the right unit. The protocol nevertheless allows a successful service-status outcome, and the driver already has the expected identity. Require `Some(judgment)` for that unit, admit its explicit `allowed`, `absent` or `unknown`, and end *not started* on a missing or mismatched answer. Add both row types to the response-binding test. This concerns pre-install timing. The later restart still checks independently. `crates/ud-exec/src/driver.rs:400`, `crates/ud-root-proto/src/reply.rs:1759`, `crates/ud-exec/tests/run.rs:3613,3648`.
>
> Accept the conservative *uncertain* quarantine if PID 1 loses the request-submission acknowledgment. It can cost the owner a decision before any package was installed. It confers no authority to resend or upgrade, and a narrower outcome is unnecessary for this gate. Stop still reaches the command admission boundary before the upgrade. A desk restart after judgment gives no durable permission to skip ahead. Recovery follows admitted commands under the existing uncertain-run rules. A13 exercised Stop at actual restart and desk loss during the package step. The exact gap between judgment and upgrade is a source ruling. `crates/ud-exec/src/run.rs:2167,2198`, `crates/ud-exec/src/driver.rs:1000`, `crates/ud-store/src/adopt.rs:238`, `docs/trials/vm-stage1-acceptance.md:115,454`.
>
> Generated owners now expand against loaded units of the relevant type, applying the drop-in naming rules to both canonical identities and aliases. A concrete prefix service remains a root. Template and slice-prefix expansion retain their special treatment. Failure to list or read the scope refuses. A type-wide generated file genuinely affects every loaded member of the type, so an error or unsafe action on one member is a valid reason to stop, even after installation. The reported type-wide leg demonstrates the operational cost: automatic Restore could also refuse until the owner removed the generator. `crates/ud-root/src/units/names.rs:91,139`, `crates/ud-root/src/units/show.rs:455,485,531,587`, `docs/trials/vm-stage1-acceptance.md:416`.
>
> ### Recovery, target limits and evidence
>
> The recovery sentence follows the last changed package operation with a recorded outcome. A refused update uses the captured `dpkg --audit` text where available. A changed Restore or a missing audit uses the refusal class. This identifies possible unfinished work. The sentence correctly asks the owner to inspect dpkg and configure *all* pending packages only when appropriate. A later successful changed Restore clears it. Accept can leave it visible because Accept configures nothing. The reported `host_busy` until the hold is decided is consistent with re-check as the final step. `crates/ud-web/src/view_updates.rs:809,955`, `crates/ud-web/templates/click_batch.html:13`, `docs/trials/vm-stage1-acceptance.md:458,502`.
>
> The revised retry text correctly distinguishes the ten-second window for starting another status read from an individual invocation’s timeout. The trigger qualification correctly distinguishes a native-qualified recipient from independently establishing and dispatching two co-installed instances. Retain the five release deferrals: checkpoint diagnostic wording, uninspected files in `dpkg --verify`, environment-file paths with spaces, stock Debian linked-keyring support, and distinguishing a staged helper from a completed read. A target needing the linked keyring waits for it. `docs/DESIGN.md:7850,9850`, `docs/PLAN.md:20576`, `docs/reviews/astra-p361.md`, Part 2.
>
> For a template-bearing package, the checker can lose the entire `systemctl show` result and leave the proposed service card monitor-only. A system selection can still update such a package without that service appearing among the frozen restart and health checks. The first target waits for a fix or other demonstrated accepted coverage **if its acceptance depends on that service**. Otherwise first release is the appropriate compatibility gate. In particular, a successful package update on a test machine supplies no evidence by itself that SSH or a database still accepts connections. `crates/ud-adapters/src/checker.rs:2517`, `crates/ud-store/src/system.rs:193`, `crates/ud-core/src/system.rs:482`, `docs/trials/vm-stage1-acceptance.md:476`.
>
> For ambiguous origins, the system form initially checks every pending package and marks the affected one. On submission, the store constructs the selected and excluded sets, then rejects the entire click if **any selected origin** is unestablished. No partial batch is created. The owner can explicitly exclude the package. If the solver subsequently needs to change it, the driver stops before upgrading anything. This is safe and the displayed selection is honest. On the first target’s copy, exercise the included refusal and, if intended, the excluded selection when the target has this condition. Supporting equivalent Debian origins can wait until first release unless the target needs that package updated. The VM’s individual-row ambiguity result does not establish a successful system click with it selected. `crates/ud-web/templates/inventory.html:48`, `crates/ud-store/src/clicks.rs:946,979`, `crates/ud-exec/src/driver.rs:516,543,571`, `docs/trials/vm-stage1-acceptance.md:489`.
>
> **Stage 1 evidence.** The reported 36 sessions on one staged set cover A1–A21, both A40 variants, C1, C, B, chunked B and closing inventory. The unmodified 25-package image exercised Docker and Exim’s own units, a failed run, owner Restore and clean update with four actual restarts. The wrong-architecture cache, generated drop-ins, pre-install refusal and failing trigger recipient each have a recorded outcome and recovery or refusal. Twelve services had changed invocations and were active on each image. OpenSSH, Valkey, MariaDB, chrony and Postfix had no accepted unit card and receive no VM restart credit. A12’s overlong drain remains inherited, A40 establishes end order, and interim sessions are excluded. These qualifications support the checkbox as written for the tested build. `docs/trials/vm-stage1-acceptance.md:15,40,114,171,373,400,458,476,528`, `docs/PLAN.md:20668`.
>
> ### Milestones at `787a9e4`
>
> | Milestone | Gate |
> |---|---|
> | Stage 1 VM acceptance | **Supported for `93ba5f0` on the recorded scope.** Preserve the evidence and its qualifications. Exercise the corrected Restore and preflight cases and establish acceptance on the replacement staged build. |
> | Representative test-machine tests | **Hold normal acceptance on `93ba5f0`.** Complete archive attempt 2, correct response binding, independently confirm the fixes, and identify the staged binaries by hash. Include the already-requested fixture serial cleanup in the next code commit. Resume on the confirmed build with the owner’s go-ahead. |
> | First real-server account update / rollout | C remains closed. Report applicable build evidence and obtain explicit approval. A legacy Pi-per-user installation still needs demonstrated supported recovery, withdrawal of old wrapper trust on other hosts, and re-enrolment without database editing. |
> | First real-server system-package update | **Blocked.** Complete the representative test-machine run. Establish usable selected origins and the service coverage the target actually needs. Preserve corrected A40, follower waits, B and closing-inventory closure. Report the tested selection, Restore outcome and build, then obtain explicit owner approval. |
> | First Stage 2 incident login | Resolve both D paths, covering failed-restart journal selection and delayed incident saving after transport loss. |
> | First real-server container enrolment | Settle Compose 2.35.0 minimum-version presentation and the forward-clock case. Retain the backward-clock last-look test gap. C1 used 2.35.1. |
> | First release | Carry P353(a/b), synchronous restart/follower timing, reads admitted across withdrawal, legacy trust and recovery presentation, Decision 57 executor retirement with reachable coverage, and the signed container pre-start read for the release enabling Update. Retain P360’s four Copy/record qualifications, P361’s reader and Copy deferrals, the two target-dependent compatibility limits above and the ordinary release checklist. Both P358 Copy findings remain closed. |
>
> I inspected the source and Git history read-only. Git shows only DESIGN, PLAN and the trials record changed after `93ba5f0`. The clean checks, **2,993 passed, zero failed, 137 ignored and four skipped**, disabled-fix results, binary hashes and all VM observations are implementer-reported. I ran no tests or builds and contacted no host.

## Part 2 — Coordinator's rulings

- **Restart admission and generated drop-ins:** closed on attempt 1.
- **The archive's architecture:** attempt 2, as *Archive identity and
  Restore* states it. An older build's kept set with no evidence of the
  architecture installed then is kept, and its automatic Restore refused
  before anything changes.
- **The restart judged first:** accepted, with the matching typed judgment
  required, for both row types. This is its attempt 2.
- **The recovery sentence, the other designer's calls and the documents:**
  accepted, with the archive and preflight text corrected with the code.
- **A quarantine after a lost submission of `restart-check`:** stands.
- **A package with a template unit:** in the next round, though its gate is
  the first release. SSH is among them, and one run then proves it.
- **A candidate with an ambiguous origin:** first release. On a target that
  has one, its copy exercises the refusal and the exclusion.
- **The fixture's file-system serial:** replaced in the next code commit.
- **Order of the next round:** the code is reviewed before the whole VM
  acceptance is repeated, once, on the build that passed review.
- **Gates:** as Astra's milestone table.
