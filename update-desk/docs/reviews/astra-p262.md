# GPT-6 Astra review P262: the wording of decision 60's fallback

- **Review:** GPT-6 Astra, round P262 (2026-11-15), in its own worktree,
  of `git show 89ffd8e` (DESIGN 14.4 *Decision 60's fallback* and the
  decision 60 row of section 13), checked against both `rootread.rs`
  files at that commit and reviews P239 to P243 and P256. Documentation
  only; nothing was compiled or run.
- **Verdict:** **changes required**: two medium and two low wording
  findings. No residual from the cited rounds was omitted. No private
  operational material was found.
- **Responses:** the coordinator, in the commit that adds this record.
  Every required wording change was applied, lightly edited to the
  document's style.

Part 1 reproduces the review text, except that links into the reviewer's
worktree are written as repository paths. Line numbers refer to `89ffd8e`.

---

## Part 1 — Review text (P262)

> **CHANGES REQUIRED**
>
> Reviewed `git show 89ffd8e`, both `rootread.rs` implementations at that commit, and reviews P239–P243 and P256. The P243 group-independent rule is accurately summarized. The remaining confidentiality limits need these corrections.
>
> 1. **P262-C1 — Medium: `chmod` does not resolve LSM confinement.** `update-desk/docs/DESIGN.md:8407`. "Could make readable itself with `chmod`, unless the module forbids that too" repeats the misconception identified in P256-C1. An LSM can allow changing mode bits while continuing to deny reading. The wrapper already requires the file's owner-read bit.
>
>    Required replacement for lines 8407–8412: "For the LSM case, even when the login UID matches `/etc/passwd`, root may read a version file that the account's security context cannot read. Ownership and permissive mode bits do not override AppArmor or SELinux restrictions; allowing `chmod` does not imply allowing a subsequent read. The wrapper does not check or reproduce the account's confinement. A successful root read confirms the bytes root read, not that the account could read them."
>
> 2. **P262-C2 — Medium: the UID residual is real, but its consequence is obscured by "the account's own file."** `update-desk/docs/DESIGN.md:8403`. The stated NSS mismatch is technically correct. However, ownership checks establish ownership by the local passwd UID, not necessarily by the actual login. The current explanation addresses confinement without explaining this different failure. The earlier block also preserves a `compat` variant that the summary should include.
>
>    Required replacement for the UID bullet at lines 8403–8405: "A login UID different from the UID recorded for that name in `/etc/passwd`, for example through an NSS source before `files` or a `compat` entry. The wrapper requires the install root and version file to belong to the `/etc/passwd` UID and evaluates permissions using that UID. It does not establish that this is the login's UID. Root may therefore read a file belonging to that local UID that the actual login cannot read; the actual login need not own or be able to `chmod` it. Ownership checks restrict eligible files but do not resolve this mismatch."
>
> 3. **P262-C3 — Low: owner acceptance is incorrectly recorded as complete.** `update-desk/docs/DESIGN.md:8400`, also `update-desk/docs/DESIGN.md:8383`. As specified in the review request, acceptance of the directory-service UID residual remains pending.
>
>    Replace the heading and introduction at lines 8400–8401 with: "Known limits: the fallback records LSM confinement as a limit. Owner acceptance of the NSS UID-mismatch residual remains pending. The wrapper does not establish equivalence with the login in these cases:"
>
>    Replace "Settled by decision 60's fallback, below" with: "LSM confinement is covered by decision 60's fallback below; owner acceptance of the NSS UID-mismatch residual remains pending."
>
> 4. **P262-C4 — Low: decision 60 still presents the rejected mechanism as the operative plan.** `update-desk/docs/DESIGN.md:5263`. The appended outcome is clear, but "holds until the handoff is built" contradicts it.
>
>    Replace the decision and explanation cells with: "Fallback applies: retain P243's group-independent permission check. The proposed descriptor handoff was conditional on Astra accepting its rule; Astra rejected it in P256, and it is not being built. Record LSM confinement as a known limit; owner acceptance of the NSS UID-mismatch residual remains pending." and "Root checks modes and POSIX ACLs using the UID from `/etc/passwd`, independently of login group membership. It does not confirm equivalent login confinement or UID resolution. See 14.4, *Decision 60's fallback*."
>
> No other relevant residual from the cited rounds was omitted. P256-C2–C4 concern the unbuilt handoff; recording them as unanswered is appropriate and does not mean they were fixed. P246-C4 correctly remains open.
>
> No private operational material found in the reviewed diff. Review only: no edits, commits, builds or tests.

---

## Part 2 — Responses

- **P262-C1, fixed.** The `chmod` sentence is gone. The security-module
  bullet now says ownership and mode bits do not override the module,
  that allowing `chmod` need not allow the read, and that the wrapper
  neither checks nor reproduces the confinement.
- **P262-C2, fixed.** The uid bullet now names the `compat` variant and
  says the ownership checks use the `/etc/passwd` uid, which need not be
  the login's, so the login may neither own nor be able to `chmod` the
  file root reads.
- **P262-C3, fixed.** "Owner-accepted" is removed. Both places now say
  the security-module limit is recorded and the owner's acceptance of
  the uid residual is pending (owner question D20). A closing sentence
  states that a successful root read confirms the bytes read, not that
  the account could read them.
- **P262-C4, fixed.** The decision 60 row now states the fallback as the
  decision, says the handoff is not being built, and describes what root
  does and does not confirm.

**Confirmation (review P263, 2026-11-15):** Astra confirmed that
`4502ef6` applies all four wording changes correctly. Accepted.
