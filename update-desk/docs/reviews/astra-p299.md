# GPT-6 Astra review P299: VM-0's plan corrections and libvirt, accepted with changes

- **Review:** GPT-6 Astra, round P299 (2026-11-16), in its own worktree,
  of `git show 981fffc`. That commit records VM-0, the read-only baseline
  capture on fresh Debian 13 cloud and netinst systems, and corrects the
  plan to the captured facts. Docs read only; the private raw capture
  was not inspected.
- **Verdict:** **accepted with changes.** The six corrections fit the
  accepted plan, and `Match User`'s tested scope is enough to start
  Batch 2. Astra lists what E3 must still show, including an earlier
  competing drop-in, which must be refused.
  - **C1 (Medium):** polkit orders rule files by basename across
    directories, so the product rule's exact filename and its position
    must be specified and tested.
  - **libvirt:** option (a), refuse stock libvirt hosts with a precise
    reason, documented prominently.

  Batch 2 may start once P298 accepts Batch 1.
- **Responses:** in Part 2.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to
`981fffc`.

---

## Part 1 — Review text (P299)

> **P299 verdict: ACCEPTED WITH CHANGES.** Batch 2 may start after P298 accepts Batch 1 and the correction and libvirt ruling below are recorded.
>
> Reviewed `981fffc` against its parent and P295/P297. No edits, builds, tests, commits, pushes or operational host actions. This reviews the recorded VM-0 evidence; the private raw capture was not inspected.
>
> 1. **P299-C1 — Medium: polkit rule precedence is described incorrectly.**
>
>    References: PLAN.md:11340 (`update-desk/docs/PLAN.md:11340`) and PLAN.md:12393 (`update-desk/docs/PLAN.md:12393`).
>
>    Polkit orders rule files lexically by **basename across directories**; directory priority breaks equal-basename ties. The directory-scanning log does not establish rule execution order.
>
>    **Failure route:** an implementation assumes an `/etc/.../90-update-desk.rules` denial precedes `/usr/share/.../60-libvirt.rules`. The vendor rule actually runs first. If it grants the subject, the later denial cannot override that result. Thus the stated rationale does not establish P290’s deny-before-grant invariant.
>
>    **Required change:** correct both passages, specify the product rule’s exact filename, and validate its position in the combined ordered fixture set. Include a test distinguishing directory priority from basename ordering. Rejecting libvirt option (b) does not remove the misleading general explanation in Batch 2.5.
>
> The six corrections otherwise fit the accepted plan. Closing session scopes supplement listener-tree retirement; `manager-early` and the empty `(sd-pam)` supplementary vector fit the normalized credential rule; the launcher change retains execution through Pi’s manager; absent spools and netinst’s residual polkit files become explicit fixture forms. The settled SSH, password and manager observations introduce no further contradiction.
>
> P295’s durability ordering and S2/S3 distinction remain intact. P297’s wrapperless exception remains separate from checked admission, with no automatic fallback after wrapper failure. The polkit absence form must retain the surrounding checks against a live or alternate authority; package/unit/activation-file absence must not bypass those checks.
>
> **Match User’s tested scope is sufficient to begin Batch 2.** Both captured directories are empty, and Batch 2.3 rejects additional configuration. This establishes a usable bounded configuration, not arbitrary drop-in compatibility.
>
> E3 must still demonstrate:
>
> - The final installed filename and complete configuration on both families, including successful product-key login, denied home-key authentication and replacement, and unchanged other-account settings and logins.
> - An earlier competing drop-in, especially an earlier matching block setting `AuthorizedKeysFile` or authentication options. OpenSSH’s first applicable matching assignment can defeat a later product block. The required result is explicit refusal before admission—not an assumption that choosing `10-` or `90-` wins. Cover both installation preflight and subsequent checks.
> - Retirement of delayed pre-authentication connections, authenticated idle connections, and orphaned processes in **closing** Pi/control scopes; preservation of unrelated administrators and refusal without signalling ambiguous connections.
> - The existing crash/recovery, actual credential, polkit activation/retained-authorization and sudo-timestamp obligations. VM-0 does not replace these.
>
> These extend the concrete cases under PLAN.md:11702 (`update-desk/docs/PLAN.md:11702`).
>
> **Libvirt ruling: adopt option (a) for this profile.** Recognize the captured unsupported configuration and report the precise socket/rule reasons. Keep system items monitor-only and retain decision 69’s enrolled-account socket checks. Do not convert refusal into wrapperless permission.
>
> Libvirt is relevant to virtualization servers, so this compatibility limit deserves prominent documentation. Nevertheless, option (b) changes the security boundary to depend on daemon authorization behavior—including the read-only socket—and still leaves enrolled accounts flagged under decision 69. That merits a separate profile extension with evidence. Socket mode alone does not establish polkit enforcement. Do not remove libvirt automatically or imply package removal is required of the owner.
>
> **Privacy:** no new private operational material found in the 264 added lines: no real address, hostname, mirror, build-host path, SSH identity, credential or thread ID. Public image/build identifiers and standard system paths are appropriate. Existing release/history sanitization obligations remain outside this commit review.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16. Recorded in PLAN Task 28b Part 2 (*Answer to
review P299*):
- **C1:** both passages corrected to basename order across directories;
  the product rule is `/etc/polkit-1/rules.d/00-update-desk-pi.rules`, and
  Batch 2.5 gains `polkit_rule_order_is_by_basename_across_directories`.
- **libvirt:** option (a), with the limit stated prominently and the
  precise socket and rule reasons; the desk never removes libvirt.
- **E3:** the competing earlier drop-in (refused at S1 and S3), the
  installed configuration, retirement of closing scopes, and the existing
  obligations are listed under E3.
