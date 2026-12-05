# GPT-6 Astra review P301: the answers to P298 (Part 2 Batch 1), changes required

- **Review:** GPT-6 Astra, round P301 (2026-11-16), in its own worktree,
  of `git show 8c11c63`. That commit answers P298 and P299-C1, and was
  written by Opus 5.5 through a helper session. Code read only, plus an
  in-memory SQLite check of migration 0044.
- **Verdict:** **changes required**; Batch 1 is not yet accepted.
  P298-C1, C2, C4, C6 and C7 are addressed, and P299-C1 is closed at
  plan level. Three findings remain:
  - **C1 (High, latent):** wrapperless identity evidence read through
    the control login can be forged by an account sharing the control
    UID. P298-C5 stays open.
  - **C2 (Medium):** a Part 1 failure still discards the stored result
    and account evidence.
  - **C3 (Medium, latent):** a refused result shows stale account
    evidence as current.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`8c11c63`.

---

## Part 1 — Review text (P301)

> **P301 verdict: CHANGES REQUIRED.** Batch 1 is not yet accepted, so P299’s prerequisite for starting Batch 2 remains unmet.
>
> Reviewed `8c11c63e8ae43077d72778ffecfe523adafe6132`. No edits, commits, pushes or real-host operations. The worktree remains clean.
>
> 1. **P301-C1 — High, latent: wrapperless identity evidence can be forged through the control login.**
>
>    References: admission.rs:572 (`update-desk/crates/ud-core/src/admission.rs:572`), admission.rs:704 (`update-desk/crates/ud-core/src/admission.rs:704`), ssh.rs:45 (`update-desk/crates/ud-adapters/src/transport/ssh.rs:45`).
>
>    **Failure route:** enrolled `ctl-twin` actually shares the control UID. On a wrapperless host with an ordinary account-owned home, it can modify the control account’s shell startup files or SSH command hooks. Those can replace the `getent passwd` response with a table reporting distinct UIDs. `resolve_identity` accepts that table, and `permission` returns `WrapperlessUnchecked`. This attack needs no root privilege. The remote `env -i` runs after the login shell starts and does not authenticate its output.
>
>    The numeric comparisons are correct, but the proposed acquisition path cannot establish the identity distinction it relies on. P297 preserves identity-collision rules while waiving privilege admission. Define an identity-only evidence path the candidate cannot forge, including when it aliases control, and test this case. **P298-C5 remains open.**
>
> 2. **P301-C2 — Medium: Part 1 failure still discards the durable separation result and independent account evidence.**
>
>    References: capability.rs:570 (`update-desk/crates/ud-adapters/src/capability.rs:570`), capability.rs:1395 (`update-desk/crates/ud-adapters/src/capability.rs:1395`), enrolment.rs:205 (`update-desk/crates/ud-core/src/enrolment.rs:205`).
>
>    **Failure route:** a trusted, bound root reply supplies valid enrolled-account evidence, but Pi’s SSH login fails Part 1’s `reads_as` check. `separation()` returns `None`. The probe computes `recorded`, but attaches it only inside `Some(Separation)`. Its transient response can show the result; the stored enrolment cannot retain it. After reload, the diagnostic—and, after activation, independently valid account evidence—is gone.
>
>    Separating `facts` from `system` fixes system refusals inside the verdict, but not this enclosing persistence dependency. Store the result independently of Part 1 success, retaining the disabled gate. **P298-C3 and its associated nesting ruling are only partially addressed.**
>
> 3. **P301-C3 — Medium, latent: refused results expose stale account evidence as current.**
>
>    References: separation.rs:389 (`update-desk/crates/ud-core/src/separation.rs:389`), separation.rs:421 (`update-desk/crates/ud-core/src/separation.rs:421`).
>
>    **Failure route:** with routes enabled, retain a system-refused result containing Alice’s `NoListedTrigger` evidence, then change the host card’s address or login before rechecking. `settings_current` becomes false, but freshness is checked only for `Passed`. The refused branch still exposes its facts, so Alice remains labelled “No listed trigger found: eligible for other gates” using the old binding.
>
>    Apply binding/currentness checks to account evidence independently of the system outcome. Preserve historical refusal diagnostics while withholding stale account eligibility. Add a refused-with-facts fixture whose host settings change. This is a presentation defect; I found no current execution consumer exploiting it.
>
> **Closure assessment:** P298-C1, C2, C4, C6 and C7 are addressed for the disabled batch. P299-C1 is closed at the planning level: basename ordering, the exact product filename, competing/equal-name negatives, libvirt option (a), and E3 additions are recorded. Their implementation tests remain future obligations.
>
> **C6 migration:** acceptable under the stated non-deployable history. Migration 0043 is unchanged; 0044 (`update-desk/crates/ud-store/src/migrations/0044_admission_policy.sql:19`) replaces its mutable table. An in-memory SQLite check confirmed that old allowances disappear, old click snapshots survive, and no policy revision is fabricated. Such old clicks lack the revision required for exception permission.
>
> **Privacy and verification:** no new private operational material found in the commit’s additions. Existing owner-specific deployment/testing arrangements in REQUIREMENTS.md:138 (`update-desk/docs/REQUIREMENTS.md:138`) and REQUIREMENTS.md:237 (`update-desk/docs/REQUIREMENTS.md:237`), plus workstation policy paths in AGENTS.md:3 (`AGENTS.md:3`), remain release-sanitization obligations. `git diff --check` passed. I did not rerun the reported Rust, JS or mutation suites; this was not a full history/secret audit.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. Recorded in PLAN Task 28b Part 2, Batch 1's
*As built (the P301 and P302 fixes)*:
- **C1 (High, latent):** answered by P302's ruling, shape (c): wrapperless
  identity reports are unverified account evidence, labelled, that never
  become checked identities or admit; P298-C5's identity path is withdrawn.
- **C2 (Medium):** the result is kept beside Part 1's record
  (`HostCapability::separation_result`), recorded whether or not Part 1's
  check passed, without fabricating its success; a pass still needs Part 1.
- **C3 (Medium, latent):** the result's binding is checked whatever its
  outcome; a refused result's diagnostic stays, and its account evidence
  shows as stale, never eligible, once the host card or the trusted
  wrapper changes. Tested with a refused-with-facts fixture.
