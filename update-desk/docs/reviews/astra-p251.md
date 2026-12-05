# GPT-6 Astra review P251: Task 28c Part B, fixes for review P249 (W-M3)

- **Review:** GPT-6 Astra, round P251 (2026-11-11), in its own worktree,
  of `git diff a60863a..51826b4`: the answer to P249 on audit W-M3, made by
  Opus 5.5 through a helper session. Code read only; the reviewer did not
  compile or run the tests.
- **Verdict:** **changes required**, with five high findings and
  non-blocking notes, including a proposed bounding rule. No private
  operational material was found.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file, for C1 to C4. **C5 is open pending owner decision D17**,
  on how to bound W-M3.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `51826b4`.

---

## Part 1 — Review text (P251)

> **CHANGES REQUIRED**
>
> Reviewed `a60863a..51826b4`; decision 53 is excluded. References below are into `51826b4`.
>
> 1. **P251-C1 — High: statoverride matching can miss the permissions dpkg applies.**
>
>    References: `update-desk/crates/ud-root/src/units/layout.rs:459`, `units/dpkg.rs:176`, `units/check.rs:1244`.
>
>    `collapse()` preserves `.` components, but dpkg strips leading `/` and `./` components during filename lookup.
>
>    Concrete route: `/opt/app/staging` is absent. Its trusted statoverride is `#1000 #0 755 /./opt/app/staging`. Candidate A ships that directory as root-owned `0755`; candidate B ships `/opt/app/staging/slot/demo.service` containing `FailureAction=reboot`. The checker misses the override and accepts A’s header. Dpkg creates the directory owned by account 1000. Pi, acting as that account, creates `slot -> /etc/systemd/system` before B unpacks, placing the unchecked unit.
>
>    The opposite mismatch also matters: `same_path()` treats `/lib/x` and `/usr/lib/x` as interchangeable when granting trust, although dpkg’s override lookup does not resolve that filesystem alias. A safe override for the other spelling cannot establish safe installation permissions.
>
>    Match dpkg’s actual override key before granting trust; refuse unresolved ambiguity. Static inspection of local dpkg 1.22.22 confirms the lookup behavior.
>
> 2. **P251-C2 — High: directories already retained for unit analysis escape the header trust check.**
>
>    References: `update-desk/crates/ud-root/src/units/check.rs:1010`, `units/check.rs:1240`, `units/check.rs:1297`.
>
>    Only `header_only()` directories enter `shipped`. A recognized drop-in directory is already retained as `Place::OwnerDir`, so its owner and mode never reach the new check.
>
>    Concrete route: a safe `demo.service` exists, but its drop-in directory does not. Candidate A ships `/etc/systemd/system/demo.service.d` as `0777`. Candidate B ships `/etc/systemd/system/demo.service.d/staging/override.conf` containing `[Unit] FailureAction=reboot`. That deeper pathname is classified as unrelated and its contents are skipped. After A unpacks, Pi creates `staging -> .`; B then installs the unchecked file as the effective `demo.service.d/override.conf`.
>
>    Apply the directory trust check to **every** shipped directory, including directories retained for another purpose.
>
> 3. **P251-C3 — High: configure-only repair still misses pending unit conffile contents.**
>
>    References: `update-desk/crates/ud-root/src/units/check.rs:1280`, `units/resolve.rs:487`, `units/check.rs:792`, `step.rs:837`.
>
>    The new loop checks conffile destination paths but never supplies pending `.dpkg-new` contents to unit analysis.
>
>    Concrete route: an unpacked, unconfigured package owns the ordinary conffile `/etc/systemd/system/demo.service`. Its current contents are safe and match the recorded old checksum; `demo.service.dpkg-new` contains `FailureAction=reboot`. Repair analyzes the current unit. The conffile destination is plain, so `judge_conffile()` accepts it. `dpkg --configure -a` then replaces the unchanged old conffile with the unchecked pending version. `--force-confold` does not retain an unmodified old conffile.
>
>    Judge pending conffile bytes at their effective destination, or refuse that pending placement before configuration. A subsequent live check is too late to establish the pre-installation guarantee.
>
> 4. **P251-C4 — High: the traversal record loses directories removed by `..` resolution.**
>
>    References: `update-desk/crates/ud-root/src/units/resolve.rs:280`, `units/resolve.rs:400`, `units/resolve.rs:447`, `units/check.rs:1299`.
>
>    `Traversed` records ancestors of the final resolved pathname, not every directory used during resolution.
>
>    Concrete route: a pre-existing root-owned link is:
>
>    ```text
>    /opt/alias -> /opt/staging/slot/../../systemd/system
>    ```
>
>    `/opt/staging` is initially absent. Candidate A ships it as `0777`; candidate B ships `/opt/alias/demo.service` with reboot-capable contents. Before installation, the resolver lexically produces `/opt/systemd/system/demo.service`. Its traversal record omits `/opt/staging`, so A’s unsafe header passes.
>
>    After A unpacks, Pi creates `/opt/staging/slot -> /etc/systemd/system`. Kernel resolution now follows that link, applies the two `..` components, and finishes at `/etc/systemd/system`. B installs the unchecked unit there.
>
>    Preserve the complete resolution trace, including components later removed by `..` or an absolute symlink target.
>
> 5. **P251-C5 — High: individually harmless candidate links can compose into an unchecked unit destination.**
>
>    References: `update-desk/crates/ud-root/src/units/resolve.rs:504`, `units/resolve.rs:515`, `units/check.rs:1218`.
>
>    Candidate links are resolved against the pre-installation filesystem without incorporating other candidate links.
>
>    Concrete route: root-owned `/etc/demo-base` exists; `/opt/a` and `/opt/b` are absent. The transaction supplies:
>
>    ```text
>    A: /opt/a -> /etc/demo-base
>    B: /opt/b -> /opt/a/../systemd/system
>    C: /opt/b/demo.service containing FailureAction=reboot
>    ```
>
>    A’s target is unrelated to units. Before A exists, B’s target resolves lexically to `/opt/systemd/system`, also unrelated. C’s contents are skipped. Unpacking A, B, then C makes B resolve through `/etc/demo-base/..` to `/etc/systemd/system`, where C installs the unchecked unit. All directories can remain root-owned `0755`; no race or maintainer script is needed.
>
>    Account for transaction-supplied resolution changes, or refuse affected placements.
>
> **Non-blocking notes**
>
> - **C2’s package-set coverage is correct:** `apt.rs:473` refuses half-installed packages and error states before configuration; `apt.rs:476` includes unpacked, half-configured, triggers-awaited and triggers-pending packages. `step.rs:391` adds that pending set to unit checking. The remaining C2 problem is pending content, not an omitted status.
> - **C3’s diverted-link exception is checked at the correct location:** `check.rs:1233` passes the diversion destination to `judge_link()`, whose `on_disk()` comparison uses the resolved destination.
> - Existing directories belonging to packages outside the transaction receive the strict filesystem checks whenever a written path traverses them. Access and default ACL checks are conservative because they ignore the ACL mask.
> - `DESIGN.md:6903` incorrectly says dpkg resets an existing shipped directory’s mode. Static inspection of local dpkg 1.22.22 shows the existing-directory return precedes ownership/mode installation. Checking those headers can remain a conservative policy, but the documentation should distinguish that policy from dpkg behavior.
> - I established no concrete ordinary Debian 13 package regression and found no private operational material. The reported host scan remains limited compatibility evidence.
> - **Further concrete placement routes remain**, as listed above: metadata lookup mismatches, omitted directory headers, pending conffiles, incomplete traversal traces, and interacting candidate links. I recommend bounding further work with this rule:
>
>   > Before each dpkg phase, judge every downloaded or pending payload at its effective unit or generator destination. Every directory entry used in resolution must remain protected from non-root modification. Transaction-induced path changes that the checker does not model are unsupported and refused before dpkg runs. Maintainer-script effects, links independently created by root processes after the check, and decision 45’s accepted systemd timing effects remain the stated residuals.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

Each fix refuses with `unit_link_unsupported`, naming the path.

| Finding | Response |
|---|---|
| P251-C1 statoverride matching misses dpkg's key | The override is looked up by dpkg's key: every leading `/` and `./` is stripped, one `/` is put back in front, and nothing else is normalised. The key is compared exactly, with no `/lib` ↔ `/usr/lib` alias. Two records for one key count as untrusted. |
| P251-C2 retained directories escape the header check | Every directory a candidate ships goes through the header and statoverride check, including drop-in directories kept for unit analysis. |
| P251-C3 repair misses pending conffile contents | **Refused, not analysed.** For each package dpkg will configure, each installed conffile's `.dpkg-new` is looked for, without following links. A pending file whose conffile destination is on or near the unit or generator directories, or cannot be judged, refuses before dpkg runs. Non-conffile `.dpkg-new` files only survive a half-installed unpack, which repair already refuses. |
| P251-C4 traversal loses directories removed by `..` | The walk records every entry it reaches. That includes components a later `..` removes and those crossed while following a link target, for every strict walk. Ancestor recording no longer stops early. |
| P251-C5 candidate links that compose | **Open, pending owner decision D17.** Recorded in DESIGN 14.4. |

### Notes

- DESIGN now says that dpkg leaves an existing directory's owner and mode
  alone. Checking an existing directory's header is a conservative policy,
  not dpkg's behaviour.
- **Read-only scan:** on the same Debian 13 host, none of the 5,958 installed
  package links crosses one of the 10 untrusted packaged directories.
- All four P251 tests fail against `e7118a3`'s unit check and pass with the
  fix.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2429 passed,
    0 failed, 19 ignored; all 361 root-ns tests passed;
  - fmt, workspace clippy, and `ud-root` clippy with and without hooks
    pass;
  - both `ud-root` release builds and their scans pass.
