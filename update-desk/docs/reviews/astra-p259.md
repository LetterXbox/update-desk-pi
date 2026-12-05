# GPT-6 Astra review P259: the W-M3 structural rule (design, before code)

- **Review:** GPT-6 Astra, round P259 (2026-11-15), in its own worktree,
  of the design study `docs/research/wm3-structural-20261115.md` at
  `66f1584`. Design read only; nothing was built.
- **Verdict:** **rule accepted with changes**, with the reviewer's
  wording, one high and one medium finding, and notes on change-set
  completeness, regressions and decision 63. Acceptance of the technical
  rule does not amend owner decision 63.
- **Response:** the coordinator put the bound of W-M3 back to the owner
  (decision 63) with these findings. It is settled by decision 64
  (2026-11-16, DESIGN 13 row 64): the rule is not built, and C1's route
  joins P258-C1 and C2 as a recorded limit (DESIGN 14.4 *Known limit,
  decision 64*). C2, a false refusal of the rule, does not arise.

Part 1 reproduces the review text unchanged, except that links into the
reviewer's worktree are written as repository paths. Line numbers refer to
the study at `66f1584`.

---

## Part 1 — Review text (P259)

> **RULE ACCEPTED WITH CHANGES**
>
> Reviewed `66f1584`. The structural approach is sound, but §5 does not yet provide a complete change set, and the regression conclusions are stronger than the scan supports. Acceptance of the technical rule does **not** amend owner decision 63.
>
> The wording I would review an implementation against is:
>
> > Before each dpkg phase, enumerate every payload it may install and conservatively account for every native-dpkg namespace operation that can affect its placement, including diversion, staging, backup, promotion, replacement, removal and rollback.
> >
> > Resolve each placement using descriptor-based observations of the current filesystem. Refuse unless every routing dependency—parents, followed symlink entries, their target components, and components crossed before `..`—remains protected from non-root modification and retains the same lookup meaning throughout the checked phase.
> >
> > An absent component may become a real directory only if its creation and effective ownership, permissions and inherited ACLs preserve that protection. A re-shipped entry, including a directory symlink dpkg preserves, is allowed only when all relevant operations preserve its routing meaning and protection; matching before-and-after states alone is insufficient.
> >
> > The payload entry being replaced is not itself required to remain unchanged unless another placement uses it as a routing dependency. Judge every payload at its effective unit or generator destination, or refuse the placement. Retain the existing refusal of unit placements through non-merged symlinks.
> >
> > Maintainer-script effects, links independently created by root processes after the check, and decision 45’s accepted systemd timing effects remain the stated residuals.
>
> This is a sufficient, conservative acceptance rule. It does not promise to accept every safe transaction.
>
> 1. **P259-C1 — High: §5 omits dpkg-created temporary links that can redirect a later archive entry.**
>
>    References: `docs/research/wm3-structural-20261115.md:186`, `docs/research/wm3-structural-20261115.md:194`, `docs/research/wm3-structural-20261115.md:213`.
>
>    Concrete route, with protected ancestors:
>
>    ```text
>    Existing:
>      /opt/gate -> /var/lib/demo-state       root-owned symlink
>      /opt/gate.dpkg-tmp                     absent
>      /var/lib/demo-state/                   root-owned 0755
>      /var/lib/demo-state/user/              Pi-owned
>      /var/lib/demo-state/user/slot          -> /etc/systemd/system
>
>    Candidate archive, in this order:
>      /opt/gate                             regular file replacing the link
>      /opt/gate.dpkg-tmp/                    directory, root-owned 0755
>      /opt/gate.dpkg-tmp/user/slot/demo.service
>        containing [Unit] FailureAction=reboot
>    ```
>
>    During replacement, dpkg backs up the old symlink as `/opt/gate.dpkg-tmp`. Its documented unpack behavior makes a **symlink copy** for that backup and removes backups after installation completes. Thus the later payload in the **same archive** can traverse the backup link. The directory header does not repair this: dpkg preserves a symlink that already resolves to a directory.
>
>    Before unpack, the payload’s path is absent and appears unrelated to units. The proposed change set records the permitted directory creation at `.dpkg-tmp`, but misses dpkg’s competing creation of a symlink there. The payload consequently reaches Pi’s `slot` and installs an unchecked unit.
>
>    This is native dpkg behavior, not a maintainer-script residual or decision 63’s package-link composition.
>
>    **Required change:** include generated temporary-name mutations and collisions, derived from **all relevant archive entries**, including regular-file replacements. Conservatively refusing a routing dependency that intersects such a mutation is sufficient; exact simulation is unnecessary. Pending conffile `.dpkg-new` handling does not cover this route.
>
> 2. **P259-C2 — Medium: “a package drops it” incorrectly equates lost package ownership with removal of a filesystem entry.**
>
>    References: `docs/research/wm3-structural-20261115.md:65`, `docs/research/wm3-structural-20261115.md:190`.
>
>    Concrete ordinary package-transition pattern:
>
>    ```text
>    Installed A and B both list /usr/share/demo-common/.
>    B owns /usr/share/demo-common/b.dat.
>    New A moves its own assets elsewhere and drops that directory.
>    New B retains the directory and upgrades b.dat.
>    ```
>
>    A’s installed-minus-candidate list marks `/usr/share/demo-common` as changed. B’s payload traverses it, so the proposed rule refuses. But losing A’s ownership does not remove the shared, nonempty directory: its routing meaning remains unchanged.
>
>    This creates a false refusal for ordinary package splits and ownership transfers. The installed-state scan cannot detect it because its hypothetical candidates retain their old lists.
>
>    **Required change:** distinguish possible filesystem removal from disappearance from one package’s list. A conservative removal approximation is acceptable, but its false refusals must be explicitly acknowledged and evaluated; they cannot support the stated zero-regression conclusion.
>
> **Change-set completeness**
>
> Beyond C1, the implementation contract needs these distinctions:
>
> - **Conffiles:** cover unpack-time staging and configure-time promotion, deletion and backup names, including `remove-on-upgrade`. Preserve relevant flags instead of assuming a list of conffile names describes the operations. The current parsers return names and discard those flags. Neither `--force-confdef` nor `--force-confold` guarantees that the old file remains.
> - **`dpkg-maintscript-helper dir_to_symlink` and `symlink_to_dir`:** their filesystem transformations are maintainer-script effects under the supplied threat model. They remain residuals; they must not be silently claimed as covered by the archive change set.
> - **`Replaces`, `Conflicts`, disappearance and deconfiguration:** retain the existing wrapper safeguards. For permitted takeovers, account for the actual entry replacement and its temporary names, across package ownership boundaries. An ownership transfer alone is not a namespace mutation.
> - **Triggers:** trigger-handler writes are maintainer-script effects. The existing deferred-trigger checks remain relevant, but do not turn handler-created paths into predictable archive operations.
> - **Force options:** the explicit wrapper options are `confdef` and `confold`. Any effective options permitting additional overwrite, directory replacement or diversion behavior must either enter the operation model or be refused. Trusted configuration does not make its placement effects disappear.
> - **Hard links:** retain source-path checks and account for the resulting object type. “Link entries” must include hard-link operations, not just `Kind::Symlink`.
>
> Consequently, I do not accept the 80–120-line estimate as established. The missing work is defining the mutation inventory, not merely looking up `Traversed` entries.
>
> **The allowances and replay**
>
> Both allowances are sound with the strengthened wording:
>
> - A newly created real directory is safe only when the parent remains protected, absence is established at the effective entry, all competing operations are considered, and effective permissions remain safe throughout creation.
> - An identical re-ship is safe when it preserves **routing behavior and protection throughout the phase**. Exact link text and root ownership are necessary evidence, not a complete temporal proof.
> - Keeping an existing directory link is sound only while its target continues to resolve to an existing directory. Its target components must also satisfy the invariant. Otherwise dpkg can take its replacement branch.
>
> Distinguish routing entries from payload leaves explicitly. A normal conffile update must not fail merely because its final regular-file contents change; “every entry” and “re-shipped exactly” are otherwise too broad.
>
> I agree that the strengthened rule refuses all **17 recorded routes**. The replay correctly retains conffile dereferencing, pending-payload refusal, diversion destinations, unsafe-directory checks and complete traversal traces. It also refuses P251-C5. **C1 above is an additional route not refused by §5 as currently specified.**
>
> **Regression assessment**
>
> The scan is useful evidence about one installed snapshot, not proof of zero ordinary Debian 13 upgrade or first-install refusals.
>
> It cannot establish candidate headers, changed link targets, dropped entries, package splits, directory/link transitions, fresh-install ordering or cross-package interactions. On-disk types may also reflect maintainer-script transformations rather than archive types.
>
> Concrete compatibility risks include:
>
> - a harmless directory-link retarget followed by another package’s payload;
> - replacement of a stale or dangling documentation link with a real directory;
> - dropping a link traversed by another candidate;
> - the shared-directory transition in C2;
> - fresh installation of a multi-package set whose payload traverses a link another package introduces.
>
> These are transition classes, not claims that I observed a particular Debian release exhibiting them.
>
> Also, after §3 removes `judge_link`, a newly shipped dangling link **with no payload using it** is not inherently refused by R. The first-install statement at `docs/research/wm3-structural-20261115.md:168` needs correction.
>
> **Decision 63**
>
> The study correctly says R refuses P251-C5 and therefore changes decision 63. That decision remains the owner’s.
>
> I do **not** agree with §6’s stronger claim that modelling necessarily closes C5, or that exhaustive R-model is the only sound alternative.
>
> There are two separate obligations:
>
> 1. Establish that Pi cannot redirect any possible placement.
> 2. Judge the payload at every resulting unit/generator destination.
>
> A conservative, bounded model can establish the first while deliberately retaining decision 63’s exception to the second. It would follow affected payload suffixes through possible package-link states, prove protection on every reachable branch, and refuse unknown states or exhausted bounds. Only certified trusted-package-link compositions would receive the classification exception; directory-replacement and Pi-controlled routes would not.
>
> That accepts the protected P251-C5 composition while rejecting P255-C1 and P258-C1/C2. It preserves a **bounded guarantee with an explicit unjudged-payload residual**, not the full guarantee that every placed unit is judged.
>
> Some reasoning about changed paths—or a conservative equivalent—is necessary to permit such compositions safely. Exhaustive before/after enumeration and full payload classification are not demonstrated necessities. A capped protection model offers bounded runtime and a plausible engineering alternative, but this study does not establish its implementation cost. Nor is R-model complete merely by enumerating endpoint combinations: C1’s temporary states must be covered too.
>
> **Non-blocking notes**
>
> - Keep decision 44/54’s vendor exemptions and the existing systemd analysis unchanged.
> - Remove the case fixes only after their coverage is demonstrably supplied by the replacement invariant.
> - Describe first-install and dropped-link refusals as compatibility limits, separately from accepted security residuals.
> - The revised R is the simpler proof obligation; that technical preference does not authorize changing decision 63.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.
