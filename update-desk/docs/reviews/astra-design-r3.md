# GPT-6 Astra design review R3 — findings and responses

- Review: GPT-6 Astra, independent design/plan review R3, 2026-10-22, a fresh
  round given the original brief, R1 and R2 findings, the author's responses
  and the open owner choices.
- Reviewed: head `442a04b5751f919980136c63aee87a90e2bf6d5a` against the R2
  head `a79719afac343ccbb0856a57d19a3f7cb994651c` (DESIGN, PLAN and mockup
  revision 3). The reviewer reported the checkout unchanged.
- Verdict: **changes required**. 2 Important (A, B) and 3 Minor (C–E).
- Responses: Opus 5.5, in DESIGN revision 4, PLAN revision 4, mockup
  revision 4 and a correction to the R2 matrix (same commit as this file).

Part 1 reproduces the review text, unchanged except that link targets were
rewritten from absolute local paths to repository-relative references with
the revision-3 line number. Part 2 is the response matrix.

Status values as in the R2 matrix. "Resolved" is the author's design-level
claim until a later review agrees; nothing here is implemented or run.

---

## Part 1 — Review text (R3)

> **Verdict: changes required.** Reviewed
> `442a04b5751f919980136c63aee87a90e2bf6d5a` against
> `a79719afac343ccbb0856a57d19a3f7cb994651c`.
>
> R3 resolves most R2 findings. Two Important design gaps remain in
> quarantine recovery and staged-artifact lifetime. This is **not code,
> deployment or update approval**.
>
> "Resolved" below means the design and planned tests address the
> finding—not that implementation or runtime validation passed.
>
> **R2 Important findings**
>
> 1. **Credential forwarding — resolved.** DESIGN §§6.3/7.3 and PLAN Task 0b
>    V3 now fail closed per API mode, inspect all headers/URL/body, and
>    prohibit enabling an unvalidated mode. Task 17 tests refusal. Actual
>    redirect behavior remains pending.
>
> 2. **Arbitrary executable template — resolved within the stated threat
>    model.** DESIGN §3.1 replaces arbitrary executable/flag combinations
>    with reviewed registry entries; assistant suggestions cannot supply
>    paths or unknown programs. PLAN Tasks 1/7 include the `touch version`
>    counterexample and suggestion rejection. The actual registry and each
>    supported probe still require implementation review; basename matching
>    is not executable identity verification.
>
> 3. **Persistent resource exclusion — partially resolved.** DESIGN §5.2 and
>    PLAN Tasks 11/12 establish durable quarantine across restart, terminal
>    batches and new approvals. However, the proposed lifting conditions can
>    incorrectly classify a resource as quiescent. See Important finding A
>    below.
>
> 4. **APT substitution — resolved for v1.** DESIGN §§3.3/4.2/4.3 and PLAN
>    Task 9 make `index_checked` non-ready, with no override. M6's staged
>    `.deb` method explicitly promises only top-level enforcement. Its real
>    enforcement remains future validation.
>
> 5. **Remote artifact delivery — resolved for v1; partially resolved across
>    the full plan.** Local-only readiness in DESIGN §4.2 and PLAN Task 9
>    closes the immediate missing-file problem. Task 22 defines remote
>    staging, but its cleanup lifetime conflicts with Stop and uncertainty.
>    See finding B.
>
> 6. **Atomic initial configuration — resolved.** DESIGN §§6.1/6.8 provide
>    `POST /api/settings/assistant/configure`, recent authentication,
>    revision CAS and credential-journal integration. Task 14 explicitly
>    covers partial failure and concurrent first saves.
>
> 7. **Request-count and automatic recovery claims — resolved in design,
>    pending validation.** DESIGN §§6.7/7.3/7.7 distinguish model turns from
>    an owner message and disable retries, compaction and cache warming. V6
>    covers overflow, length, transient errors, long streams and tool
>    continuations. Installed `agent-session.js:2391` confirms
>    `_checkCompaction` returns before both recovery and threshold logic
>    when disabled. **That is source confirmation, not a run.**
>
> 8. **Assistant Stop — resolved.** DESIGN §§5.3/7.6 consistently
>    distinguish stopping a run from ending a session, specify
>    supervision-dependent revocation, preserve dispatched steps, and
>    provide the 15-second abort deadline plus shutdown ladder. Tasks
>    15/19/21 now have appropriately conditional tests.
>
> **R2 minor findings**
>
> - **m1, encoded streaming holdback — resolved.** DESIGN §9.4 uses the
>   longest encoded match; Task 13 covers every split position and
>   single-character chunks. Correct matching and flushing remain
>   implementation tests.
> - **m2, setup-link history — resolved in design.** DESIGN §9.1 and Task 5
>   require immediate `replaceState`. The response matrix incorrectly
>   describes its future browser test as already tested; see Minor C.
> - **m3, wire/types and snapshot fields — resolved in the specified
>   contracts.** DESIGN §§3.2/4.4/7.5 and Task 15 now include `scope_rev`,
>   `HOME`, template/registry revisions and narrowly constrained
>   `UiCancel`. The mockup still omits `HOME`.
> - **m4, provisional owner choices — resolved.** DESIGN §13, the PLAN
>   introduction and Task 5 require explicit owner deferral permitting a
>   provisional default.
> - **m5, running/Stop and historical pip example — resolved for the
>   requested corrections.** Mockup source provides the running toggle,
>   disabled Send, Stop, End session and local npm history. Its new
>   quarantine example introduces a separate chronology inconsistency.
>
> The requested R1 reconfirmation is therefore: **I2 resolved; I3 resolved;
> I4 resolved, including its clarification; I5 partially resolved across M6;
> I6 partially resolved; I8 resolved within scope.** I retain R2's resolved
> judgments on I1, I7, I9, M10 and M11, subject to the specific corrections
> below.
>
> **Important findings — design blockers**
>
> **A. Quarantine lifting lacks a reliable, generation-bound recovery
> contract.**
>
> References: DESIGN §5.2 (DESIGN.md:535, rev 3), PLAN Task 11 (PLAN.md:481,
> rev 3).
>
> The npm probe tests whether a process's argv contains the artifact path. A
> surviving installer child need not retain that argument. Likewise,
> observing one lock does not establish that every process dispatched by the
> earlier operation has finished. These are useful observations, but
> insufficient proof of quiescence.
>
> The planned `Lift::QuiescenceObserved(obs)` also lacks an explicit
> requirement that the observation establish quiescence, belong to the
> **current quarantine generation**, and remain applicable when the hold is
> removed. A stale page or observation must not lift a later quarantine on
> the same resource.
>
> **Minimal fix:** define lift outcomes and bind the transaction to the
> exact hold/dispatch generation. Reject busy, inconclusive and stale
> evidence. Treat the proposed heuristic probes as advisory; where reliable
> termination cannot be established, require the explicit owner recovery
> attestation already contemplated by the design. Do not label that
> attestation verified quiescence.
>
> Add tests for a surviving child without the artifact argument,
> inconclusive probes, and an old lift request arriving after a new
> quarantine. This requires no enterprise process-management system.
>
> **B. Staging cleanup can remove inputs from a still-running installer.**
>
> References: DESIGN §4.2 (DESIGN.md:397, rev 3), DESIGN §§5.2/5.3, PLAN
> Task 22 (PLAN.md:777, rev 3).
>
> Artifact delivery says to remove the staging directory "after
> verification or on stop." Stop expressly allows a dispatched step to
> continue. An uncertain installer may also survive a verification probe.
> Neither event establishes that staged files are unused.
>
> The staging directory is batch-scoped, so cleanup after one item's
> verification could also remove another item's inputs.
>
> **Minimal fix:** retain staged artifacts while any relevant dispatched or
> uncertain operation may use them. Tie cleanup to all consumers of that
> directory, with quarantine-aware recovery; Stop alone must not trigger
> deletion. Test Stop during a delayed artifact read, uncertainty across
> restart, and multiple items sharing a batch directory.
>
> This blocks the **M6 staging contract**, not the decision to keep v1
> local-only.
>
> **Minor findings — documentation and consistency**
>
> **C. One response-matrix sentence overclaims testing.**
> Matrix m2 (reviews/astra-design-r2.md:272, rev 3) says setup cleanup was
> "tested in a headless browser." Task 5 lists an unchecked future test, and
> no setup application exists. Change this to "planned headless-browser
> test," or provide clearly scoped evidence for an actual standalone
> experiment. Pi's compaction claim, by contrast, is correctly labelled
> source reading.
>
> **D. Mockup chronology and frozen environment need correction.**
> The quarantine banner (mockup.html:159, rev 3) says
> `demo-local/npm_global` has been quarantined since October 20, yet the
> same page shows two npm operations on that resource completing on October
> 21. Reorder the dates or explain a lift and subsequent quarantine.
> Review's "exact" environment (mockup.html:266, rev 3) still omits `HOME`;
> include the frozen value.
>
> **E. Small plan/type discrepancies remain.**
>
> - Task 11 names `OwnerRecentAuth`; Task 5 defines `OwnerSession` and
>   `RecentAuth`. Specify the intended composition or use the established
>   names.
> - The probe registry schema currently describes version argv/parser
>   entries, while M6 requires a "registry hashing program." Define that
>   separate typed capability when specifying Task 22.
> - PLAN's self-review still cites "mockup.html revision 2."
> - Listed `Consumes` dependencies point backward, but "every task lists"
>   its dependencies is not literally true—for example, Task 15 has no
>   `Consumes` declaration.
>
> These are documentation corrections rather than additional architectural
> blockers.
>
> **Review-record fidelity and remaining validation**
>
> Part 1 of `astra-design-r2.md` preserves the eight Important findings,
> minor concerns, prior dispositions, owner choices and limits supplied in
> this brief. I have no independent original R2 transcript to certify
> byte-for-byte reproduction.
>
> The matrix appropriately distinguishes design resolution from pending Pi
> validation and identifies its statuses as author claims. Its blanket
> closure of quarantine and full remote staging needs qualification
> following findings A/B. The new R1 historical-status note accurately
> preserves R2's partial judgments. The author's headed-Chromium report
> remains an author report; I did not independently verify it.
>
> Future implementation validation includes actual probe-registry behavior,
> credential-journal crash recovery, stream redaction, Pi V1–V9, Stop races
> and installer artifact enforcement. Merely inspecting frozen hashes and
> argv will not establish every installer's byte-enforcement behavior. None
> is claimed tested here.
>
> All five owner choices remain open; this review selects none.
>
> **Checks and limits**
>
> - Read the requested repository documents, revision diff, mockup source,
>   relevant installed Pi source/docs, and saved synthetic E1
>   outputs/harness.
> - E1's six saved runs report exit 0 and the documented startup responses.
>   They do not validate R3's new settings or provider behavior.
> - `git diff --check a79719a 442a04b` passed.
> - Final `git status --porcelain=v1` was empty; HEAD remained exactly
>   `442a04b5751f919980136c63aee87a90e2bf6d5a`; no remote was listed.
> - No repository or scratch files were created or modified. No agents, Pi
>   executions, model requests, real SSH, browser sessions, deployments,
>   upgrades, pushes or publication.
> - Mockup layout, contrast and keyboard behavior remain unvalidated. I
>   decline to judge hostile same-UID isolation, enterprise multi-user
>   controls, real provider interoperability or real updater behavior.
>
> **Process exception:** I mistakenly read the generic
> `using-superpowers/SKILL.md` under `~/.codex/plugins`, contrary to your
> blanket restriction on `~/.codex` reads. I did not read owner profiles,
> keys, auth files or configuration.

---

## Part 2 — Response matrix

No finding is disputed.

| # | Finding | Response | Where | Status |
|---|---|---|---|---|
| A | Quarantine lift not generation-bound; probes treated as proof | Holds carry `hold_id` and `quarantine_gen`. Quiescence probes are **advisory** registry entries recording `busy`, `no_holder_seen` or `inconclusive` against the generation; none lifts a quarantine and the UI never says *quiescent* or *verified*. Lifting always needs the owner's recovery attestation with recent auth, naming `hold_id` and `quarantine_gen`; one transaction rejects a stale generation (409) or a latest advisory of `busy`, records the attestation as a claim together with the advisory it was made against, and releases the hold. | DESIGN 5.2; PLAN Task 11 (`check_quiescence`, `lift_quarantine`, `surviving_child_without_artifact_argument_not_called_quiescent`, `busy_advisory_blocks_lift`, `inconclusive_advisory_allows_attested_lift_only`, `stale_lift_after_new_quarantine_rejected`), Task 12 | Resolved in design and plan |
| B | Staging cleanup could remove a running installer's inputs | Staging directories are per item (`stage/<batch_id>/<item_id>/`). A directory is removed only after every dispatch of the item has a recorded exit and its holds were released normally, or after a quarantine lift commits; Stop, verification and batch terminal states never delete it; failed removals are retried and shown. | DESIGN 4.2; PLAN Task 22 (`stop_during_delayed_artifact_read_keeps_staged_file`, `uncertain_item_keeps_staging_across_restart_until_lift`, `items_sharing_a_batch_do_not_remove_each_others_files`) | Resolved in design and plan (M6) |
| C | R2 matrix m2 claimed a test that has not run | Corrected in place to "planned (PLAN Task 5), not run", with a note saying what was changed and why. | reviews/astra-design-r2.md m2 | Resolved |
| D | Mockup quarantine predates later npm batches; Review env lacks `HOME` | Quarantine now starts 2026-10-22 06:51 from a later batch, after the 2026-10-21 batch, and shows the last advisory result with the caveat that it proves nothing. Review's frozen env includes `HOME=/home/demo`. | mockup.html | Resolved (mockup) |
| E | `OwnerRecentAuth`; registry hashing capability; stale self-review; Consumes wording | Task 11 now uses Task 5's `OwnerSession` and `RecentAuth`. The registry has typed sections `version`, `hash`, `quiescence`, and a program cannot be used outside its declared capability (DESIGN 3.1; Task 1 test `registry_program_refused_outside_declared_capability`); staging uses a `hash` entry. Self-review cites mockup revisions 2–4. Task 15 now declares "Consumes Tasks 0 and 13"; the header states that only Tasks 0 and 1 consume nothing. | DESIGN 3.1, 4.2; PLAN header, Tasks 1, 11, 15, 22, self-review | Resolved |

### R2 items R3 judged partially resolved

| R2 / R1 | R3 gap | Closed by |
|---|---|---|
| R2 3, R1 I6 | Lift could treat heuristics as proof; no generation | A |
| R2 5, R1 I5 (M6) | Staged-file lifetime | B |

### Reviewer process exception

R3 reports having read a generic plugin instruction file under
`~/.codex/plugins` despite the brief's restriction on that directory, and
states that no profile, key, auth or configuration file was read. That
directory is not part of this repository; nothing from it is used here. The
owner has been told.

### Remaining validation (not claimed)

As R3 lists: probe-registry behaviour, credential-journal crash recovery,
stream redaction, Pi gate V1–V9, Stop races and installer artifact
enforcement. All five owner choices remain open.
