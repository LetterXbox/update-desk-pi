# GPT-6 Astra review P327: DESIGN 15.2.8, outside package changes (changes required)

- **Review:** GPT-6 Astra, round P327 (2026-11-17), a design review, in
  its own checkout, of `git show eeb02f2`: the 15.2.8 block "Outside
  package changes between a check and an action", written by Opus 5.5
  through a helper session after the findings of P324 to P326. Read
  only.
- **Verdict:** **changes required.** The lock invariant is sound in
  principle, and the residue (drift between lock holders, detected
  rather than prevented) is accepted for Stage 1; `Debug::NoLocking` is
  not required. There are five findings:
  - three high: the comparison set for system-run restarts, the
    expected intermediate state, and the next Restore's admissible
    states;
  - two medium: the detection claim, and capture after a mismatch.
- **Responses:** in Part 2.

---

## Part 1 — Review text (P327)

> **P327 verdict: changes required.** The lock invariant is sound in principle, and I accept detected drift between lock holders for Stage 1. The amendment needs the following clarifications before it closes P324-C1, P325-2 and P326-C1–C3.
>
> 1. **High — The comparison set is insufficiently defined for system-run restarts.**
>    **Location:** `DESIGN.md:17923`, with the scope extension at line 17983.
>
>    Section 15.2.1 backs up the system run’s effect set. That does not necessarily include every tracked package whose unit is subsequently restarted, or the excluded set X.
>
>    **Failure scenario:** the system run updates A. An outside manager then changes tracked package B, which is outside the backup/effect set. The desk checks A and restarts B’s unit. B’s change is discovered only afterwards—the same ordering problem as P325-2.
>
>    **Required wording:**
>    > The comparison vector is separate from the mutation effect set and backup coverage. It includes every covered package, including unchanged and absent packages; the system selection’s frozen excluded packages; and the tracked packages whose units the desk will operate. Guard-only membership does not authorize package changes or extend restore coverage.
>
> 2. **High — The expected intermediate state is not sufficiently specified.**
>    **Location:** `DESIGN.md:17920` and line 17932.
>
>    An effect set specifies version transitions; it does not specify all intermediate dpkg statuses or trigger lists. Section 14.4 explicitly says maintainer-script trigger activations cannot be predicted. Accepted Batch 1 also establishes that the package step can legitimately leave effect packages unpacked for the wrapper to configure.
>
>    **Failure scenario:** after apt exits, an outside manager leaves pending work. Treating the first subsequent read as “what our step left” adopts that work. Conversely, interpreting the amendment as requiring fully installed packages at this boundary rejects the accepted unpack/configure sequence.
>
>    **Required change:** define phase-specific state predicates, retaining §14.4’s status, error-flag, trigger and recipient checks:
>    > The signed inputs establish the permitted versions, absence states and state transitions. Observations validate those expectations; they do not enlarge them. Intermediate fields that cannot be derived must be established and bound to this request while exclusion still holds, before releasing the lock. If that evidence is unavailable, refuse before further mutation.
>
>    Unpacked packages and checked deferred triggers may be legitimate intermediate states. Half-installed packages, error flags or unrelated pending work must not become acceptable merely because their versions match.
>
> 3. **High — A later refusal must not reopen an older restore baseline.**
>    **Location:** `DESIGN.md:17974`.
>
>    “The run’s recorded state or … its backed-up version” does not distinguish the original post-update baseline from the latest proven package state.
>
>    **Failure scenario:** backup A1; successful update A2; successful package restore A1. An outside manager installs A2 before the guarded service stop, which refuses. If the next Restore permits either the original recorded A2 or backup A1, it downgrades the outside installation. That would weaken the successful-restore ledger guard introduced in `a9ec318`.
>
>    **Required wording:**
>    > Determine admissible states from the latest established package-operation outcome. Once package restoration succeeded, only the backed-up state is admissible; a later service/path failure never reopens the earlier post-update baseline. For a partially completed package restore, a fresh read may select only explicitly permitted pre-restore or backup states. Sign that exact complete selection, then revalidate it under exclusion before mutation. Missing, inconsistent or unresolved evidence refuses; no unguarded restore is permitted.
>
>    Preserve the existing prohibition on recovery while a previous command may still be running.
>
> 4. **Medium — The residue and disclosure overclaim detection.**
>    **Location:** `DESIGN.md:17945` and line 17969.
>
>    The cooperative-manager threat boundary is reasonable. But “an outside change … is found” is broader than these comparisons can establish.
>
>    **Failure scenario:** a cooperating manager reinstalls a package at the same version and leaves the same compared dpkg state. Files may change, yet the comparison passes. Section 14.4 already acknowledges this residual. Changes that leave and return to the expected state are likewise not an execution history.
>
>    **Required wording:**
>    > The next protected comparison detects differences in the specified package-state vector. It does not prove that no outside operation occurred. Same-version reinstalls, changes leaving identical compared state, and changes outside the comparison vector can go undetected.
>
>    Put this qualification on the host help page alongside the lock-protocol boundary. Retain existing package-script and apt-hook limitations; a hook refusal must not be presented as proof that nothing changed.
>
> 5. **Medium — “Nothing further is sent” conflicts with required evidence capture.**
>    **Location:** `DESIGN.md:17926`.
>
>    Section 15.2.8 requires bounded incident capture after failure. Literally stopping all requests prevents that capture.
>
>    **Required wording:**
>    > On mismatch, no further mutation is dispatched or executed, including subsequent stages within the current wrapper request. Bounded read-only capture and outstanding-request reconciliation remain permitted. Record the mismatch and any earlier changes, and quarantine the host.
>
>    This also makes clear that a mismatch cannot fall through to automatic restore or a best-effort service start.
>
> **Answers to the remaining decisions:**
>
> - **Residue versus `Debug::NoLocking`:** I do **not** require `Debug::NoLocking` merely because a gap exists. The residue form is acceptable once the comparisons above are implementable and enforced. An under-lock checkpoint could supply otherwise unknowable intermediate evidence; the alternative lock shape is another route. Its bare-apt probe does not establish the real wrapper contract.
>
> - **Required evidence:** exercise the actual package step and hook with contention; demonstrate continuous exclusion from the hook through apt’s final dpkg child, including a real multi-dpkg transaction; inject drift before configure and each subsequent stop/path/start; and cover unchanged packages, absence, partial restores and repeated recovery. Assert that no later mutation runs—not merely that final verification fails. Include Batch 4’s tracked-unit restarts and rerun affected Batch 1/2 acceptance cases.
>
> - **Next Restore and half-configured packages:** refusing them is sound for Stage 1. **Accept** releases quarantine by owner decision; it does not repair the package or establish health. Preserve failed-state evidence and ordinary pending-work admission checks after acceptance.
>
> - **Signed expectations:** correct as the source of authority. A signature alone does not make a newly observed baseline legitimate. Retry reads may select among previously authorized states, with the exact selection checked again under the lock. The extra effect-version check in `a9ec318` is useful and necessary, but does not alone establish intermediate-state provenance.
>
> - **Compatibility:** the amendment intentionally strengthens accepted apt behavior. It must preserve Batch 1’s unpack/configure sequence, Batch 2’s uncertainty and recovery rules, and §15.2.8’s capture requirement. Its opening “every … mutation” should explicitly be scoped to the listed apt workflows, so it does not impose dpkg locking on account/npm methods.
>
> Read-only review of `eeb02f2`, the supplied review history and relevant implementation changes. No edits, commits, builds, tests or host access.

---

## Part 2 — Responses

- **The five findings go to the design helper** for a revised
  amendment, which Astra then re-reviews (P328). The implementation and
  the VM evidence Astra lists follow the accepted wording.
