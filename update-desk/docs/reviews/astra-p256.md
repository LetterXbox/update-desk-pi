# GPT-6 Astra review P256: the kernel-handoff rule for decision 60 (design, before code)

- **Review:** GPT-6 Astra, round P256 (2026-11-15), in its own worktree,
  of the design study `docs/research/fd-handoff-20261115.md` at
  `f5c0576`. Owner decision 60 made the handoff conditional on Astra
  agreeing its *holding* rule first. Design read only; nothing was built.
- **Verdict:** **rule rejected**, with two high and two medium findings
  on the mechanism. Astra judges a recorded owner limit the better
  course.
- **Response (coordinator):** decision 60's fallback applies. Root's
  file read keeps review P243's group-free rule, and the login-time
  differences it cannot see are recorded as a known limit. The handoff
  is not built, so findings C2 to C4 need no answer. See DESIGN 14.4,
  *Decision 60's fallback*.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
the study at `f5c0576`.

---

## Part 1 — Review text (P256)

> **RULE REJECTED**
>
> The proposed wording is: “root reads only through a read-capable descriptor that a process running as the item's account holds and hands over.”
>
> I cannot agree to that as closure of all four earlier findings under the stated confidentiality property. Holding an `O_RDONLY` descriptor does not establish that the holder can currently read through it. Linux security modules can enforce permissions again at read time. This is a concrete remaining route, not a demand to recover the opener’s credentials.
>
> The required boundary remains: **“Root’s read must not disclose bytes that the item’s account could not itself read.”** Recording the remaining LSM gap as an owner-accepted limit is the better course unless the design supplies a mechanism that establishes that boundary. Descriptor passing could still improve the DAC/group boundary, but it does not close the entire gap.
>
> All study references below are into `f5c0576`.
>
> 1. **P256-C1 — High: descriptor possession does not prove current read permission.**
>    References: `docs/research/fd-handoff-20261115.md:19`, `:45`.
>
>    Concrete route: the account opens its version file read-only. An SELinux policy change subsequently denies that account’s available domains read access, without closing the descriptor. A trusted writer then changes the file’s contents. The account retains the descriptor but cannot read the new bytes. It can nevertheless send the descriptor over an allowed Unix connection: sending `SCM_RIGHTS` does not perform the sender’s file read. An allowed root domain receives it and reads the new bytes.
>
>    `F_GETFL`, ownership, regular-file type, link count, mount identity and inode identity can all pass. Root’s before/after metadata checks can also pass because the file remains stable during root’s read. The confidentiality property fails.
>
>    This distinguishes ordinary DAC permission changes—which generally leave an open descriptor usable—from read-time LSM revocation. The assertion at line 19 is therefore too strong. Ownership and `chmod u+r` at line 25 do not override mandatory access controls. Checking whether the LSM permits **connecting** does not cover this route.
>
> 2. **P256-C2 — High: passed directory descriptors give Pi control of enumeration position.**
>    Reference: `docs/research/fd-handoff-20261115.md:54`.
>
>    `SCM_RIGHTS` transfers a reference to the same open file description, including its directory offset.
>
>    Concrete route: `site-packages` contains two matching package `.dist-info` directories, which the deterministic reader must reject as ambiguous. Pi positions the directory descriptor after one matching entry and passes it to root. Root enumerates the remaining entries and finds exactly one, whose genuine `METADATA` advertises the target version. Pi supplies that file’s descriptor and a matching account-side claim. Root can then confirm a version that the complete directory listing would reject.
>
>    No inode, mount, link-count or directory-metadata change is needed. An initial rewind is insufficient if Pi retains a duplicate and changes the shared position during a multi-call enumeration.
>
>    The design needs an enumeration method whose position Pi cannot manipulate, or must keep `dist-info` disabled. `dup` does not provide isolation. Reopening the directory would need an explicit reconciliation with line 45’s prohibition on reopening; it is not a transparent implementation detail.
>
> 3. **P256-C3 — Medium: one refusal code does not cover the existing absence and detail channels.**
>    Reference: `docs/research/fd-handoff-20261115.md:53`.
>
>    Concrete route: Pi sends an unrelated, otherwise admissible descriptor for a signed path beneath a directory the account cannot search. With the existing walk semantics, a missing ancestor or file produces a successful **absent** result; an existing file whose identity differs produces a descriptor refusal. Pi learns whether the inaccessible path exists. Receiving a descriptor first does not authenticate its relationship to that path.
>
>    Existing refusal details also identify the failing path. Changing only the code leaves that disclosure intact.
>
>    Specify one externally indistinguishable unsuccessful result for these post-receipt cases, including absence and descriptor mismatch, with no newly discovered path detail. That result must remain outside `READ_REFUSALS`; otherwise malformed submissions could turn into account-evidence fallback.
>
> 4. **P256-C4 — Medium: the claimed hard worker deadline is not guaranteed.**
>    References: `docs/research/fd-handoff-20261115.md:43`, `:90`.
>
>    Concrete route: Pi passes a descriptor backed by its FUSE daemon. Root rejects it, but closing it enters a FUSE flush operation that the daemon does not complete. Uninterruptible kernel waits need not finish when systemd sends `SIGKILL`.
>
>    A desk-side deadline can stop waiting and fail the check; `RuntimeMaxSec` plus `TimeoutStopSec` does not establish that the worker and its resources have disappeared. Record potentially stuck cleanup separately from bounded response time, and prevent retries from accumulating workers indefinitely. This is an availability correction, not a route to valid version evidence.
>
> Non-blocking notes:
>
> - The root-owned rendezvous directory, account-owned socket and signed-request binding are reasonable. `SO_PEERCRED` plus credentials accompanying the rights-bearing receive addresses ordinary cross-account socket passing. It authenticates the documented credential relationship, not the opener or the sender’s full security context.
> - The ordinary retained-descriptor, other-context and inter-account-transfer cases are not separate objections. The privileged-sender exception is explicitly admitted, but the wording must acknowledge that it does not prove an unprivileged account process held the descriptor.
> - For regular files, rejecting `O_PATH`, checking root’s mount table and matching device/inode/mount identity are appropriate. `pread` avoids the shared file-offset problem identified for directories.
> - Withholding and an LSM-denied connection may fail closed as proposed. Keeping descriptor failures outside fallback is necessary. “Evidence is the state at read time” remains acceptable; it does not excuse an incomplete directory enumeration.
> - Convergence depends on resolving the read-time LSM claim and directory-enumeration semantics before implementation. Neither is merely socket plumbing.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
