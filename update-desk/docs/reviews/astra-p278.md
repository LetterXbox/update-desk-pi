# GPT-6 Astra review P278: simpler designs for the audit's opinions (decision 59)

- **Review:** GPT-6 Astra, round P278 (2026-11-15), in its own worktree,
  at `bafd415`: a design-proposal round under owner decision 59 for the
  eight over-engineering opinions in the audit's Task B. Code read only;
  nothing was compiled or run.
- **Verdict:** **proposals for the owner.** Keep five as they are (the
  SQLite VFS, service membership, the two root descriptor walks, the
  probe's stranger handling, `reliability::malformed`); simplify three
  (the `commands/audit.rs` lint with a maintained parser, one shared
  transport for the two socket servers, DESIGN split into current rules
  and preserved history).
- **Responses:** _To be added once the owner has decided._ Nothing
  changes before then (decision 59).

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `bafd415`.

---

## Part 1 — Review text (P278)

> P278 reviewed HEAD `bafd415`, read-only. No files were edited, no builds or tests were run, and no commits were made.
>
> I recommend three changes: replace the audit lint’s hand-written syntax machinery, share the socket servers’ transport plumbing, and separate the current design from its history. Keep the other five mechanisms for now. Their apparent complexity mostly protects specific guarantees or preserves fixes for failures already found.
>
> These are proposals under decision 59, not implementation approval (`update-desk/docs/DESIGN.md:5301`). Line estimates are approximate net changes to maintained source, excluding dependencies and retaining meaningful regression tests. Review-round estimates include implementation review and likely corrections.
>
> **1. SQLite VFS — keep the descriptor binding**
>
> **What it guarantees today.** SQLite continues using the directory the desk originally opened, even if that directory or an ancestor is subsequently renamed and replaced. This covers the database, WAL, shared-memory file, rollback journal and directory sync—not just the initial database open.
>
> The mechanism also restricts accesses to registered directory/name pairs, detects descriptor reuse, and keeps registrations alive until SQLite actually closes its files. It supports simultaneous roots, including private initialization and backup destinations. It does **not** isolate malicious code inside the desk process or prevent every regular-file substitution by the desk’s own account.
>
> Evidence: `update-desk/crates/ud-store/src/vfs.rs:1`, `:153`, `:319`, `:804`; `update-desk/docs/DESIGN.md:2750`, `:2849`. This serves safe state handling and durable records before acting (`update-desk/docs/REQUIREMENTS.md:125`). Durability also depends on transaction ordering, `synchronous=FULL` and directory syncs; the VFS alone does not provide it (`update-desk/docs/DESIGN.md:2721`).
>
> **Is it over-engineered? No, relative to that guarantee.** The audit’s approximately 2,700 lines should not be treated as 2,700 removable production lines: `vfs.rs` itself is 1,373 lines, including tests and fault-injection support.
>
> **Simpler designs.**
>
> - **Ordinary SQLite plus trusted directory permissions:** remove the VFS hooks and registry; retain startup ownership, permissions and symlink checks. This is substantially smaller, but loses protection against redirection after startup, including later side-file opens.
> - **A small `xFullPathname` override alone:** retains the descriptor-shaped filename, but does not preserve the current checks on every path operation, authorized names and side-file symlinks.
> - **An isolated database worker:** could potentially supply equivalent confinement, but would introduce process lifecycle, IPC, backup handling and another failure boundary. It is not an established simplification here.
>
> P89-C4 specifically rejected assuming that `/proc/self/fd/...` alone pins SQLite’s accesses. P91-C1 and P93-C1 explain the registry and close-lifetime machinery (`update-desk/docs/reviews/astra-p89.md:38`; `astra-p91.md:35`; `astra-p93.md:23`, in the same review directory).
>
> **Cost and risk.** Keeping it removes/adds zero lines and needs no host reinstall. The ordinary-SQLite alternative might remove roughly 600–900 production lines plus some VFS-specific tests, adding 100–200 lines around ordinary opens and validation; that estimate excludes the durability tests that must remain. It changes a filesystem safety boundary and needs approximately 3–5 review rounds after an explicit guarantee change.
>
> Any replacement must revisit ancestor replacement, initialization, simultaneous roots, side-file substitution, failed opens and busy closes: `update-desk/crates/ud-store/src/durable_tests.rs:68`, `:143`, `:220`, `:444`; `update-desk/crates/ud-store/src/vfs.rs:1156`. No remote host install change is inherent.
>
> **Recommendation: keep.** I found no clearly smaller replacement that preserves the full current contract.
>
> **2. Launch-reading service membership — keep the bounded evidence rules**
>
> **What it guarantees today.** The checker identifies services associated with an installation using a defined set of evidence:
>
> - Apt package ownership and template instances.
> - Executable paths, interpreter scripts, path arguments and working directories.
> - Installation-path mentions in unit files, readable environment files and directly executed scripts.
> - Relevant mount-source paths, including links and containment.
>
> It inspects the system manager and required enrolled user managers. Missing required inspection or unresolved essential launch paths prevents an actionable card. Associated services feed health and reboot checks. Raw launch text and environment values are discarded; stored evidence contains classifications and bounded identifying information.
>
> Evidence: `update-desk/crates/ud-core/src/checker.rs:2858`, `:3998`, `:4129`; `update-desk/crates/ud-adapters/src/checker.rs:1908`; `update-desk/docs/DESIGN.md:5849`, `:5897`. This supports independent health verification and the separate approval required for rebooting (`update-desk/docs/REQUIREMENTS.md:206`, `:216`).
>
> The limit matters: **this does not prove that every service using an installation will be found.** Dynamic shell behavior, unsupported expansion and arbitrary program behavior remain outside the guarantee (`update-desk/docs/DESIGN.md:5913`). The historical evidence-based change still says “awaiting owner confirmation” at `:17037`; that status should remain explicit.
>
> **Is it over-engineered? Partly.** It resembles an interpreter, but the project already abandoned full emulation because it was unbounded and made ordinary hosts unusable. The remaining code implements a bounded evidence contract.
>
> **Simpler designs.**
>
> - **Same guarantee:** separate launch extraction, path-evidence evaluation and membership classification into focused modules, retaining the same rules. This improves readability but saves few lines.
> - **Package ownership plus literal paths only:** remove nested launch and environment interpretation. This loses currently recognized wrapper, interpreter and symlink cases.
> - **Inspect running processes instead:** executable and working-directory evidence could supplement the design, but cannot replace checks for stopped services, enabled services or pre/post-start commands.
> - **Trust the card’s named service:** simplest, but lets an incomplete assistant card omit other relevant services.
>
> P133–P137 show why those omissions matter. The evidence-based revision explicitly superseded some earlier demands for complete interpretation; those demands should not be silently reinstated (`update-desk/docs/reviews/astra-p135.md:30`; `update-desk/docs/reviews/astra-p136.md:27`).
>
> **Cost and risk.** Keep: zero lines and zero implementation rounds. Module separation would move approximately 1,200–1,400 lines and add perhaps 20–60, with little net reduction; 1–2 rounds. A reduced literal-only design might remove 500–900 lines, but changes update eligibility and health/reboot coverage; allow 3–5 rounds after owner acceptance of that loss. Neither inherently requires host reinstallation.
>
> Preserve `launch_evidence_resolves_paths`, text/mount evidence, unresolved-path behavior and acquisition privacy tests (`update-desk/crates/ud-core/tests/checker.rs:1756`, `:1808`, `:1910`; `update-desk/crates/ud-adapters/tests/checker_acquire.rs:1528`, `:1814`).
>
> **Recommendation: keep.** Improve module organization when this code next needs substantive work; do not reduce its evidence coverage merely to reduce line count.
>
> **3. `commands/audit.rs` — replace the hand-written syntax machinery**
>
> **What it guarantees today.** This is a test-only regression guard around command recovery and Stop handling. Private fields and restricted follower inputs enforce the primary boundary. The audit detects specified source changes that could bypass it: new imports, paths, macros or awaits; access to transport/signing machinery; work outside the checked closure; and statements before or after the required final follower call.
>
> The runtime rule checks the stored Stop/deadline before and after each operation, limits its timeout, and rejects late answers (`update-desk/crates/ud-exec/src/commands/bound.rs:5`). This serves decision 47’s Stop behavior and bounded command recovery (`update-desk/docs/DESIGN.md:5279`, `:13366`).
>
> The audit expressly does **not** prove arbitrary Rust semantics, inspect every allowed method or detect every synchronous wait (`update-desk/crates/ud-exec/src/commands/audit.rs:58`).
>
> **Is it over-engineered? Yes, in its parsing mechanism.** A bespoke lexer and delimiter/region parser occupy much of a 1,343-line test module. The rules themselves have a documented purpose.
>
> **Simpler design: A — use a maintained Rust parser.**
>
> Replace custom tokenization, delimiter matching, function-region discovery and expression-shape reconstruction with a test-only syntax-tree visitor. Retain explicit policy checks for:
>
> - Allowed imports, paths, macros and declarations.
> - Permitted awaits and sensitive field accesses.
> - Direct closure arguments to `Recovery::call`.
> - The exact final statement sequence after constructing `Recovery`.
>
> Allowed macro arguments must still be inspected; a syntax-tree visitor must not silently skip their token bodies. Parsing unsupported forms must fail the audit. Keep the existing negative fixtures and runtime failpoint tests. Run the old and proposed checks against the same fixture corpus during development to expose weakened rules.
>
> This removes custom parsing, not the regression guard or runtime boundary.
>
> **Alternative B — delete the audit and rely on types/tests.** Smaller, but loses specified protection against future imports, aliased waits and eager work. P210-C1 demonstrated the weakness of a simpler blacklist; P212-C1/C2 demonstrated why final-expression and closure-body checks matter (`update-desk/docs/reviews/astra-p210.md:28`; `update-desk/docs/reviews/astra-p212.md:28`, `:39`).
>
> **Cost and risk.** Option A: remove approximately 750–850 lines, add 450–650, saving around **200–400 lines**. Retain the negative fixture families beginning at `update-desk/crates/ud-exec/src/commands/audit.rs:1031`, and bounded-call integration tests at `update-desk/crates/ud-exec/tests/commands.rs:3789`.
>
> No intended runtime security-boundary change; the risk is weakening its regression coverage. The parser is a development dependency. No host reinstall. Estimate **2–3 review rounds**.
>
> **Recommendation: simplify with A.** It substitutes maintained syntax handling for custom machinery while keeping the project-specific rules visible.
>
> **4. Two root descriptor walks — keep their separate policies**
>
> **What they guarantee today.** These are related implementations, not interchangeable copies.
>
> The backup walk preserves restorable contents and metadata, including extended attributes and timestamps. It requires root-controlled parents, rejects unsupported entries and hard-linked files, bounds stored content and manifest growth, and checks opened-file identity and metadata around reads (`update-desk/crates/ud-root/src/paths.rs:18`, `:545`, `:610`).
>
> The independent root-read walk confirms a user-level helper’s copy without trusting that account. It allows user-owned trees, identifies mounts, refuses network/FUSE reads and unresolved automounts, rejects nested mounts—including same-device bind mounts—and returns a bounded digest. It does not produce the backup walk’s full restoration metadata (`update-desk/crates/ud-root/src/rootread.rs:1`, `:204`, `:528`, `:701`).
>
> These serve backup-before-change and decisions 49/50’s independent confirmation and owner-selected fallback (`update-desk/docs/REQUIREMENTS.md:221`, `:310`; `update-desk/docs/DESIGN.md:15276`).
>
> **Is it over-engineered? Partly.** There is duplicated traversal machinery, but important differences are deliberate. Root-read’s module explicitly says it mirrored the earlier walk to avoid changing reviewed backup behavior.
>
> **Simpler designs.**
>
> - **A — share small primitives:** bounded name enumeration, regular-file opening and portions of metadata decoding/hashing. Keep separate parent-opening, mount, permission, budget, metadata and error policies.
> - **B — one traversal engine with two explicit policies:** share descent and identity checks; provide separate backup and confirmation policies and output collectors. This can preserve the guarantees, but only if policy selection is fixed by the calling verb and every current distinction remains explicit.
>
> Do not select the weaker common behavior. Conversely, applying all root-read restrictions to backups changes supported behavior and is not merely deduplication.
>
> **Cost and risk.** A might remove 150–250 lines and add 100–180, saving roughly 50–100; 2–3 rounds. B might remove 650–850 and add 450–600, saving roughly 200–300; 3–5 rounds. Both touch privileged filesystem code. No intended authority change, but shared mistakes could affect both backup and confirmation.
>
> Reopen the P172/P173 race and budget cases, P219 mount handling, and P233/P234 automount findings. Preserve separate tests for backup metadata and root-read rejection/digests (`update-desk/crates/ud-root/tests/root_ns.rs:17641`, `:17720`, `:17762`, `:17788`, `:17819`).
>
> **Hosts would need the install command again** when the changed wrapper is released: trusted wrapper identity includes its bytes (`update-desk/docs/DESIGN.md:7548`).
>
> **Recommendation: keep for now.** The likely saving is small compared with the privileged-code review and rollout cost. Option A is reasonable alongside future work that already changes both modules.
>
> **5. Probe stranger handling — keep it**
>
> **What it guarantees today.** Before relying on atomic restore operations, the probe exercises the required rename flags in the actual parent directory. It holds its created files open, checks their identities around renames, and removes only entries it identifies as its own.
>
> An unexpected occupant—a “stranger”—is preserved and reported as `staging_entry`. An observed stranger outranks unsupported-operation and cleanup errors; otherwise the probe could report success while leaving a known obstacle to restore. Crash residue is refused on retry rather than assumed disposable.
>
> Evidence: `update-desk/crates/ud-root/src/paths.rs:839`; the account-helper counterpart is at `update-desk/crates/ud-xfer/src/host.rs:1089`. Design and rationale: `update-desk/docs/DESIGN.md:10547`.
>
> The guarantee is qualified: identity checks and filesystem operations are not atomic. The root implementation retains a documented root-only check-to-operation race (`update-desk/docs/DESIGN.md:10849`). It does not promise protection from arbitrary concurrent root interference.
>
> **Is it over-engineered? No.** Earlier simpler versions deleted unrelated files, moved them before checking ownership, or observed strangers during cleanup and still reported success. Those are concrete failures: P174-C3 and P175-C1/C2 (`update-desk/docs/reviews/astra-p174.md:53`; `update-desk/docs/reviews/astra-p175.md:28`, `:40`).
>
> **Simpler designs.**
>
> - **Remove identity checks:** loses preservation of unrelated entries.
> - **Probe inside a private child directory:** may reduce ordinary name collisions, but adds directory ownership, crash recovery and cleanup machinery, and changes where support is tested. It does not automatically preserve the current parent-directory contract.
> - **Simplify error precedence:** could retain “never succeed after seeing a stranger,” but loses the promised named obstruction and deterministic diagnostic precedence. The saving would be only tens of lines.
>
> I found no material simplification preserving the full behavior.
>
> **Cost and risk.** Keep: zero lines, no reinstall, no implementation rounds. A diagnostic-only reduction might save 10–30 lines; a private-directory redesign could add more than it removes and needs 3–4 rounds. Root changes require host reinstallation. This is a destructive filesystem-operation boundary.
>
> Retain the ownership, multiple-stranger and cleanup-failure tests at `update-desk/crates/ud-root/tests/root_ns.rs:11604`, `:11652`, `:11718`, `:11783`, `:11810`. P176 accepted the repaired behavior and requested these combinations (`update-desk/docs/reviews/astra-p176.md:36`).
>
> **Recommendation: keep.** The machinery is proportionate to the consequences of deleting or moving someone else’s file.
>
> **6. `reliability::malformed` — keep it**
>
> **What it guarantees today.** A stored checker result cannot yield “Can be updated reliably: yes” merely because its surviving entries say “pass.” It must have:
>
> - The current checker version and exactly seven correctly identified, ordered steps.
> - A valid sequence of pass/fail/not-run outcomes.
> - Exactly the applicable step-7 subchecks.
> - Consistent failure metadata and overall verdict.
> - A verdict consistent with the stored run state.
>
> Malformed results yield No and no purported checklist. The same interpretation supports the displayed row and click evaluation (`update-desk/crates/ud-core/src/reliability.rs:137`, `:197`, `:246`, `:326`). This serves deterministic card acceptance and the definition of Yes (`update-desk/docs/REQUIREMENTS.md:185`; `update-desk/docs/DESIGN.md:6710`).
>
> **Is it over-engineered? No.** The structural validation is approximately 108 lines. It validates persisted input; it is not a second execution of the checker.
>
> P139-C1 found that empty or missing subchecks could produce Yes. P140-C1 found passing subchecks containing contradictory failure metadata (`update-desk/docs/reviews/astra-p139.md:26`; `update-desk/docs/reviews/astra-p140.md:34`).
>
> **Simpler designs.**
>
> - **Validated result type:** deserialize through one validator and give callers a `ValidatedCheckResult`. This could make misuse harder and centralize future callers, but retains essentially these checks.
> - **Store only a verdict:** loses structural integrity checking and the inspectable explanation.
> - **Validate only when writing:** loses rejection of incompatible historical results and malformed persisted records at the point of use.
>
> **Cost and risk.** Keep: zero lines, no reinstall, no rounds. A validated-type refactor would move approximately 110 lines and add perhaps 50–150 in types and caller changes; expect 1–2 rounds and little or negative line saving. It touches the update-eligibility boundary. A persisted-format redesign would additionally introduce compatibility/migration work.
>
> Retain `malformed_or_incomplete_results_are_no` (`update-desk/crates/ud-core/tests/reliability.rs:327`), checker-output validation (`update-desk/crates/ud-core/tests/checker.rs:472`) and the Monitoring damaged-result cases documented in P139/P140.
>
> **Recommendation: keep.** A small validator preventing false authorization-related claims is a good trade.
>
> **7. Two socket servers — share plumbing, retain separate authority**
>
> **What they guarantee today.** Each Pi launch gets a private Unix socket, a fresh token, handshake-first access, request limits and redacted bounded responses. Cleanup removes only the socket inode that server created.
>
> The modes have different authority and lifetime rules:
>
> - Assistant tools can perform their permitted discovery/store operations; retirement synchronizes with mutations, and shutdown drains admitted rechecks.
> - Update tools expose only the update tool set. Calls belong to a particular open step, have a bounded queue, and cannot spill into the next step.
>
> Evidence: `update-desk/crates/ud-assistant/src/tools.rs:169`, `:358`, `:2240`; `update-desk/crates/ud-assistant/src/update_tools.rs:1`, `:386`, `:456`; `update-desk/docs/DESIGN.md:15957`. This implements commands through the desk only during an owner-started update (`update-desk/docs/REQUIREMENTS.md:219`).
>
> **Is it over-engineered? Partly.** Separate routers and state are justified. Repeated server lifecycle and request-envelope plumbing are not necessary. Some helpers are already shared.
>
> **Simpler design: A — one transport implementation, two policy wrappers.**
>
> Introduce a small shared socket owner holding the path, inode identity and serving task. Share handshake/envelope parsing and other identical pure checks where useful. Keep:
>
> - Separate route tables, tokens and per-launch state.
> - Assistant mutation locking and recheck draining.
> - Update step gating, queueing and ended-step handling.
> - Mode-specific argument validation and dispatch.
>
> The common transport must not carry a union of both modes’ privileged dependencies. In particular, do not replace the assistant’s mutation/retirement lock with the update mode’s simpler atomic flag.
>
> **Alternative B — one router containing every route with mode checks.** Reject this: it turns absent capabilities into capabilities whose denial depends on repeated checks.
>
> **Cost and risk.** A: remove roughly 250–350 lines, add 170–220, for approximately **80–150 lines saved**. No intended security-boundary change, but lifecycle or route leakage would be consequential. No host reinstall. Estimate **2–3 rounds**.
>
> Preserve P47-C2’s replacement-socket protection, P46/P47 retirement/draining behavior, and P215-C1/C3’s decoded-secret and queued-call fixes (`update-desk/docs/reviews/astra-p47.md:42`; `update-desk/docs/reviews/astra-p215.md:29`, `:39`). Relevant tests include exact routes, handshake ordering, real-socket retirement, secret IDs and closing queued calls (`update-desk/crates/ud-assistant/tests/tools.rs:261`, `:304`, `:350`; `update-desk/crates/ud-assistant/tests/update_tools.rs:282`, `:339`).
>
> **Recommendation: simplify with A.** Share the transport lifecycle while preserving separate authority and shutdown semantics.
>
> **8. DESIGN.md as an append-only log — separate current rules from history**
>
> **What it guarantees today.** The document preserves design rationale, numbered owner decisions, review responses and known limits. Those records help prevent accidental reversal of decisions. Its opening also states the relationship to requirements and identifies designer decisions separately (`update-desk/docs/DESIGN.md:3`, `:19`).
>
> However, this is a documentation convention, not an enforced append-only mechanism. The 17,058-line document combines current specification, superseded proposals and implementation history. Readers must reconstruct which statement applies.
>
> Examples include the superseded product description at `update-desk/docs/DESIGN.md:25`, historical authentication rules amended by decisions 52/62 at `:5294` and `:5304`, and the evidence-membership proposal still marked pending at `:17037`. P232 explicitly noted a historical description of a removed API field (`update-desk/docs/reviews/astra-p232.md:30`). The audit also identifies stale DESIGN/PLAN statements (`update-desk/docs/reviews/audit-2026-11.md:155`).
>
> **Is it over-engineered? Yes, as the primary reading interface.** Preserving history is valuable; making every reader reconcile it is unnecessary.
>
> **Simpler design: A — current specification plus decision/history records.**
>
> - Make DESIGN a concise entry point to current subsystem specifications.
> - Preserve numbered owner decisions, their dates, status and supersession relationships in a dedicated register.
> - Preserve historical proposals and “as built” narratives in explicitly historical documents.
> - Keep existing review reports intact.
> - Attach requirement, decision and review references to each current guarantee.
> - Provide an old-section-to-new-section cross-reference map.
>
> Moving text must not convert “proposed,” “awaiting owner confirmation,” or an accepted residual into an unconditional guarantee. Pending questions remain pending.
>
> **Alternative B — an index over the existing file.** Cheap and safe, but readers still encounter contradictory eras of design.
>
> **Cost and risk.** A would relocate roughly **11,000–13,000 lines** out of DESIGN and add perhaps 100–300 lines of indexes and status mappings. Initially, repository-wide line savings should be approximately zero; relocation is not deletion. Any later removal of duplicated prose should be separately reviewed.
>
> No runtime security-boundary or installation change. The risk is documentary: losing a qualification, approval status or traceable reference. Validate links, decision-number preservation, requirement coverage and known-limit coverage. Estimate **2–3 review rounds**, preferably split by subsystem.
>
> **Recommendation: simplify with A.** Preserve the record while making the operative rules readable.
>
> | Item | Verdict | Recommended option | Net lines saved | Risk of recommended work | Review rounds |
> |---|---|---|---:|---|---:|
> | SQLite VFS | No | Keep descriptor binding | 0 | No change | 0 |
> | Service membership | Partly | Keep bounded evidence rules | 0 | No change | 0 |
> | `commands/audit.rs` | Yes | Maintained parser; retain audit rules | 200–400 | Medium: regression coverage | 2–3 |
> | Root descriptor walks | Partly | Keep distinct implementations for now | 0 | No change | 0 |
> | Probe stranger handling | No | Keep | 0 | No change | 0 |
> | `reliability::malformed` | No | Keep | 0 | No change | 0 |
> | Socket servers | Partly | Shared transport, separate policies | 80–150 | Medium: lifecycle/authority | 2–3 |
> | DESIGN log | Yes | Current spec plus preserved history | ≈0; 11k–13k relocated | Medium: lost qualifications | 2–3 |
>
> If the owner accepts these recommendations, the order of work should be:
>
> 1. Establish the documentation structure and decision/status map first. Move historical material without rewriting its meaning.
> 2. Consolidate socket transport plumbing in one bounded change, retaining the two policy wrappers and their tests.
> 3. Replace the audit’s syntax machinery, preserving its existing rules and negative fixtures.
> 4. Complete the current-specification extraction against the reviewed implementations.
>
> The recommended code changes save roughly **280–550 maintained lines**. None inherently requires hosts to rerun the install command; the privileged wrapper and its filesystem mechanisms remain unchanged.

---

## Part 2 — Responses

_To be added once the owner has decided._
