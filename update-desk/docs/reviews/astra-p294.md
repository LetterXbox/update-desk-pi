# GPT-6 Astra review P294: Task 28b Part 2's plan, the P293 answers, changes required

- **Review:** GPT-6 Astra, round P294 (2026-11-16), in its own worktree,
  of `git show 4c69254` (the author's answer to P293, on top of
  `b32e24e`). Docs and code read only; nothing was built or run.
- **Verdict:** **changes required**, with three findings, down from five.
  P293-C1, C4 and C5 are closed at plan level.
  - **C1 (High):** SSH retirement could kill other administrators'
    connections; where ownership is unresolved, completion must refuse
    without killing.
  - **C2 (High):** installer death after the rename and before the sync
    reopens the admission window.
  - **C3 (Medium):** S2's zero-Pi-process rule contradicts the restarted
    manager.

  Batch 1 is not cleared yet. Implementation evidence stays with the
  batch reviews.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`4c69254`.

---

## Part 1 — Review text (P294)

> **P294 verdict: CHANGES REQUIRED.**
>
> Reviewed `4c69254` against P293 and the P288/P290 contract. No edits, builds, tests, commits, pushes or operational host actions. All line references below refer to `4c69254`.
>
> **P293-C1, C4 and C5 are closed at plan level.** The public-key location, normalized group rule, and universal reader restrictions answer those findings. **C2 and C3 remain open**, and the retirement wording introduces another contradiction.
>
> 1. **P294-C1 — High: SSH retirement can terminate unrelated administrator connections.**
>
>    References: PLAN.md:10295 (`update-desk/docs/PLAN.md:10295`), PLAN.md:11040 (`update-desk/docs/PLAN.md:11040`).
>
>    The exemption requires all user-side processes to belong to one other account; every unclassifiable connection is terminated.
>
>    **Failure route:** an administrator’s SSH session contains both the login-user processes and a `sudo` root child. A literal process-based implementation fails the single-account exemption. An incomplete connection/session mapping also places a legitimate administrator connection directly in the termination branch. Protecting the installer’s ancestry does not protect the owner’s other administrative sessions.
>
>    **Required change:** identify the connection’s authenticated account independently of its descendants’ credentials. Explicitly preserve other-account administrative connections, including privileged descendants and connections without command channels. Where ownership or generation cannot be established safely, **refuse completion without killing that connection**; unresolved connections must never be accepted as harmless exemptions. Retain retirement of identified old pre-authentication workers and Pi/control connections.
>
>    Add real preservation cases alongside the existing retirement cases: another administrator’s shell with a root child, an authenticated idle connection, and ambiguous classification. `ssh -N` alone does not establish absence of a PAM/logind session.
>
> 2. **P294-C2 — High: installer death reopens the unsynced-completion admission window.**
>
>    References: PLAN.md:10935 (`update-desk/docs/PLAN.md:10935`), PLAN.md:10997 (`update-desk/docs/PLAN.md:10997`), PLAN.md:11033 (`update-desk/docs/PLAN.md:11033`).
>
>    The assertion that installer death leaves only *in progress* or a fully synced *complete* record is false.
>
>    **Failure route:** rename the complete record, then kill the installer before the directory sync. The kernel releases its lock, but the renamed record remains visible in memory. S3 acquires the lock and sees *complete* although the required durability boundary was never completed.
>
>    **Required change:** define recovery after lock-holder death. Before admission, trusted recovery must establish the exact publication’s durability under exclusion, or S3 must refuse until installer recovery establishes it. Lock availability and a visible complete record are insufficient.
>
>    Test **process death without reboot**, followed immediately by S3 before any installer retry, particularly after the complete-record rename and on sync failure. The nonblocking try-lock avoids a wait cycle on this lock; it does not solve crash recovery.
>
> 3. **P294-C3 — Medium: S2’s zero-Pi-process requirement contradicts restarting Pi’s manager.**
>
>    References: PLAN.md:10310 (`update-desk/docs/PLAN.md:10310`), PLAN.md:10992 (`update-desk/docs/PLAN.md:10992`).
>
>    **Failure route:** step 7 successfully starts Pi’s manager under Pi’s UID; step 8 then applies the new S2 requirement that no process of Pi’s UID exists. A correct installation necessarily fails.
>
>    **Required change:** require zero Pi processes at the retirement checkpoint before restart. At S2/completion, require absence of retired subjects and permit the newly established manager and its explicitly checked process set. Test that the new manager passes while a surviving old subject refuses.
>
> **Batch 1 is not cleared by this revision.** Its disabled-data-model boundary remains sound, but the plan prerequisite needs the three corrections above and an updated disposition replacing “Open for review: none.”
>
> The implementation details and observations can remain with their scheduled batch reviews: bounded SSH recognition and reload-generation evidence, crash/recovery tests, actual credentials, successful key authentication, and E3/E4 integration evidence. The `Match User` ruling remains conditional; VM-0 must establish a viable enclosing configuration before Batch 2, with E3 confirming it.
>
> **Privacy:** no new private operational material found in this commit’s additions. Existing owner-specific edge-reuse and testing arrangements remain in REQUIREMENTS.md:143 (`update-desk/docs/REQUIREMENTS.md:143`) and REQUIREMENTS.md:237 (`update-desk/docs/REQUIREMENTS.md:237`). P266/P290’s release/history sanitization obligations remain open; this was not a full history audit.

---

## Part 2 — Responses

Answered in `460fb17`, PLAN Task 28b *Answer to review P294*. P295
judged C1 to C3 closed at plan level.
