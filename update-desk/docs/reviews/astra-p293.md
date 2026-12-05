# GPT-6 Astra review P293: Task 28b Part 2's plan, the P291 answers, changes required

- **Review:** GPT-6 Astra, round P293 (2026-11-16), in its own worktree,
  of `git show b32e24e` (the author's answer to P291, on top of
  `9908db9`). Docs and code read only; nothing was built or run.
- **Verdict:** **changes required**, with five findings, down from nine.
  The reader matrix, resource classes, polkit evidence, socket and secret
  checks and per-entry-point freshness substantially answer P291.
  - **C1 (High):** Pi's key path is not traversable by Pi.
  - **C2 (High):** old SSH connections survive the reload.
  - **C3 (High):** completion is visible before its syncs.
  - **C4 (Medium):** the installer's supplementary-group rule contradicts
    the profile.
  - **C5 (Medium):** the final policy's reader exception and DESIGN
    wording.

  The three departures from the contract's letter are accepted, and all
  five open items are ruled on.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`b32e24e`.

---

## Part 1 — Review text (P293)

> **P293 verdict: CHANGES REQUIRED.**
>
> Reviewed `b32e24e` against `9908db9`, P291, and the P288/P290 contract. No edits, builds, tests, commits, pushes or host operations. References below use line numbers at `b32e24e`.
>
> The revised reader matrix, resource classes, polkit evidence, socket/secret checks and per-entry-point freshness substantially address P291. Five issues remain.
>
> 1. **P293-C1 — High: the proposed SSH key path is inaccessible under the existing installation permissions.**
>
>    References: PLAN.md:10248 (`update-desk/docs/PLAN.md:10248`), bundle.rs:150 (`update-desk/crates/ud-root-proto/src/bundle.rs:150`).
>
>    Pi’s effective `AuthorizedKeysFile` moves beneath `/etc/update-desk/ssh/`, but the installer makes `/etc/update-desk` root-owned `0700`. OpenSSH checks an authorized-keys file using the target user’s access rights.
>
>    **Failure route:** configuration validation and `sshd`’s effective-settings query succeed, but Pi cannot traverse the parent directory, so the product key cannot authenticate. Both baseline families fail the required usable-login outcome.
>
>    **Required change:** specify a root-controlled, Pi-traversable public-key location and exact permissions, while preserving secret confidentiality. Establish successful real key authentication as well as denied replacement. This does not require making Pi’s home root-owned.
>
> 2. **P293-C2 — High: clearing the key and reloading SSH does not retire connections using the old authentication configuration.**
>
>    References: PLAN.md:10266 (`update-desk/docs/PLAN.md:10266`), PLAN.md:10888 (`update-desk/docs/PLAN.md:10888`).
>
>    Reloading the listener does not replace every existing SSH connection’s configuration. The retirement description covers Pi sessions and processes, but not an old connection still awaiting authentication.
>
>    **Failure route:** before first migration, Pi installs another key in its writable home. A client opens an SSH connection before the reload and delays authentication. Its pre-authentication workers need not have Pi’s UID or a Pi logind session. After the retirement census, it authenticates through the old configuration and creates a new Pi session.
>
>    **Required change:** establish a retirement boundary that also excludes delayed authentication through old SSH workers before S2/completion. Add a VM case that opens the connection **before** the reload and attempts authentication after retirement; a fresh reconnect test alone does not cover this. Include already-authenticated connections with no command channel yet.
>
> 3. **P293-C3 — High: completion becomes externally visible before its durability step finishes.**
>
>    References: PLAN.md:10875 (`update-desk/docs/PLAN.md:10875`), PLAN.md:10926 (`update-desk/docs/PLAN.md:10926`).
>
>    S3 requires a complete record. Step 9 makes that record visible by rename and then syncs its directory; the plan says the rename itself enables S3. No installer/admission exclusion spans that interval. The preceding key-file replacement also lacks an explicit durability sequence.
>
>    **Failure route:** pause installation after the complete-record rename but before directory sync. A concurrent probe can obtain admission and dispatch work, contrary to the requirement that execution remain disabled until durable completion. The proposed interruption test’s “never admitted in between” assertion cannot hold as written.
>
>    **Required change:** serialize external admission against the installer through completion of the required syncs, including the restored key’s publication. Test a concurrent S3 request at these boundaries, alongside power-cut/retry tests.
>
> 4. **P293-C4 — Medium: the installer still rejects a credential set the revised profile explicitly accepts.**
>
>    References: PLAN.md:10340 (`update-desk/docs/PLAN.md:10340`), PLAN.md:10907 (`update-desk/docs/PLAN.md:10907`).
>
>    C5 permits an empty supplementary vector or the redundant primary GID. Transition step 5 still says to refuse “any supplementary group.”
>
>    **Failure route:** the supported baseline reports `[primary_gid]`; credential admission accepts it, but installation refuses it.
>
>    **Required change:** use the same normalized numeric permitted-set rule during prerequisites, transition and runtime checks. If step 5 means additional account memberships rather than the process vector, state that distinction explicitly.
>
> 5. **P293-C5 — Medium: the final policy still has contradictory execution exceptions and wording.**
>
>    References: PLAN.md:9879 (`update-desk/docs/PLAN.md:9879`), PLAN.md:9887 (`update-desk/docs/PLAN.md:9887`), DESIGN.md:8351 (`update-desk/docs/DESIGN.md:8351`).
>
>    The final policy prohibits Pi-chosen system-item execution without a passed result, yet `Unsealed` preserves today’s card readers. Conversely, DESIGN says such a host runs no Pi-chosen code **at all**, while PLAN expressly permits independently admitted enrolled-account execution.
>
>    **Failure routes:** an unsealed root-prefix npm card with a GitHub upstream still launches its selected `registry_version` program through control; an enrolled account with complete fresh admission legitimately runs despite DESIGN’s blanket prohibition.
>
>    **Required change:** reconcile the policy, selector, tests and DESIGN. Under the stated final policy, refuse unsupported system-context program readers on never-sealed hosts too, retaining safe fixed reads. Scope the blanket prohibition to system-item execution and exploration, preserving the explicitly admitted enrolled-account case.
>
> The requested rulings are:
>
> | Departure | Ruling |
> |---|---|
> | **(a) Q5: refuse aliases instead of masking them** | **Accepted.** P291-Q5 explicitly permits this narrowing. Both canonical spellings remain masked; an added alias must invalidate admission. No accepted alias-bearing host is required. |
> | **(b) Product `Match User` block** | **Accepted as the narrowly supported form.** P290 refuses *unsupported* `Match` forms, not every possible `Match`. Exact recognition and effective-setting evidence remain required. |
> | **(c) Separate enrolled admission on a host without a system-item pass** | **Accepted.** A fresh authenticated result may establish an account’s complete decision-69 state independently. Missing or unsupported evidence for that state means watch-only; merely receiving a sealed reply is insufficient. This does not reinstate Q1’s rejected opt-in. |
>
> | Open item | Ruling |
> |---|---|
> | **1. Inactive polkit at pre-start** | **Accepted for subsequent checks**, with completed transition evidence, established absence of an old authority, and the checked activation/loading path. Initial installation or re-establishment must still start and identify the fresh authority. E3’s reboot/activation evidence remains mandatory. |
> | **2. `Match` scope ending at the drop-in boundary** | **Conditional on VM-0/E3 evidence.** Do not assume the boundary. Establish valid enclosing configuration and effective settings for Pi, control and another account. The stated stop-before-Batch-2 fallback is appropriate. This does not resolve C1 or C2 above. |
> | **3. Unsealed hosts losing updates and exploration** | **Accepted.** This is the declared fail-closed policy and must be explained accurately. Safe monitoring may remain; C5 resolves its executable-reader exception. |
> | **4. Login lock during checks** | **Accepted.** Serialize/drain conflicting product sessions, permit the fixed probe chain, and report contention as temporary unavailability/re-check. Contention must not reuse stale admission or create a lock cycle. |
> | **5. Unsupported readers causing monitor-only/unavailable results** | **Accepted.** Refusal satisfies A6; `version-run` remains optional. Do not imply an unavailable installed version was successfully monitored. |
>
> I found **no new private operational material in the examined additions**. Existing owner-specific edge-reuse and testing arrangements remain in REQUIREMENTS.md:143 (`update-desk/docs/REQUIREMENTS.md:143`) and REQUIREMENTS.md:237 (`update-desk/docs/REQUIREMENTS.md:237`). P266/P290’s release and history sanitization obligations remain open. This was not a complete history audit.

---

## Part 2 — Responses

Answered in `4c69254`, PLAN Task 28b *Answer to review P293*. P294
judged C1, C4 and C5 closed at plan level; C2 and C3 continue as
P294-C1 and C2.
