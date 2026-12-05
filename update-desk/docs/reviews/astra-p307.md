# GPT-6 Astra review P307: Part 2 Batch 2 Part A (root's checks 2.1 to 2.5), changes required

- **Review:** GPT-6 Astra, round P307 (2026-11-16), in its own worktree,
  of `git show 7685c12`: Batch 2 Part A (fixtures from the VM-0 capture,
  the family filter and the recognisers for identity, PAM, SSH, systemd
  and polkit), written by Opus 5.5 through a helper session. Code read
  only, plus two local checks by the reviewer (the stock `systemd`
  package's contents, and a memory-only Linux-PAM probe).
- **Verdict:** **changes required.** The commit may stay as disabled
  groundwork; the gate stays shut.
  - **Rulings:** the coordinator's family filter is sound as a candidate
    filter, provided every recogniser passes. The fixture form needs C7's
    correction. The author's calls are reasonable within the profile, with
    the group rule incomplete (C3, C4) and a masked `LoadState` showing
    only that the mask resolves.
  - **Limits:** judging the installed state only, and the locale refusal,
    are acceptable for now. Missing generator source and unmeasured
    wrapper bytes are not defects, but neither may be claimed. Partial
    stock-unit coverage may not stay a limit (C6).
  - **P290 §2 ruling:** the checking connection's own stock logind scope
    may refer to the masked control manager, under narrow conditions.
  - **Findings:** five Highs (C1 to C5) and two Mediums (C6, C7).
- **Responses:** in Part 2.

Part 1 reproduces the review text. Line numbers refer to `7685c12`.

---

## Part 1 — Review text (P307)

> **P307 verdict: CHANGES REQUIRED.** Commit `7685c12` may remain as disabled groundwork, but Part A is not acceptable as a completed recogniser batch. The wrapper still returns `separation: None`, fixtures remain `Pending`, and the production gate remains closed.
>
> Ruling 1 is sound as a **candidate-family filter**, subject to every recogniser passing. Ruling 2 needs the correction in C7: whitespace equivalence must follow the consuming parser. The SSH filename, netinst’s absent product polkit rule, locale rule, dynamic-UID exclusion, initial load-report requirement, and recorded rule-install instant are reasonable within the declared profile. Combining group and gshadow membership is reasonable but incomplete as described below. `LoadState=masked` establishes mask resolution only; retirement, active-process absence, jobs and reload state still need their planned checks.
>
> Installed-state-only recognition and the documented locale refusal are acceptable intermediate limits. Missing generator source and unmeasured wrapper bytes do not themselves establish defects, but neither reproducibility nor binary identity should be claimed. Incomplete stock-unit coverage cannot remain merely a recorded limitation: C6 demonstrates a baseline failure.
>
> **P290 §2 ruling:** **Yes, conditionally**, as a narrow amendment permitting the checking connection’s own stock logind session scope:
>
> - Root must independently bind the current fixed probe process and SSH connection to that exact control-UID logind scope. Its filename or description alone is insufficient.
> - The scope must match a captured, reviewed logind-generated form, including effective properties and absence of unsupported overrides. Permit only the demonstrated `Wants=`/`After=` references to the canonical numeric control-manager instance.
> - Every protected spelling must still resolve to its persistent mask after reload. No control manager, retained descendants, or unresolved activation job may exist. `After=` supplies ordering; `Wants=` must demonstrably fail to activate the masked manager.
> - This exemption must not cover arbitrary units, other control sessions, aliases, stronger dependency forms, or unclassified scopes. Ambiguity refuses.
> - Both-family VM evidence must demonstrate successful control SSH/checks, failed control-manager activation, preservation of permitted managers, and the same behavior after reboot.
>
> The present conservative refusal is appropriate until those conditions are implemented and evidenced.
>
> 1. **P307-C1 — High: valid systemd assignment syntax bypasses the control-user scan.**  
>    `update-desk/crates/ud-root/src/separation/systemd.rs:198`
>
>    **Failure scenario:** an installed service contains `User = update-desk`. Systemd ignores whitespace around `=`, but `strip_prefix("User=")` misses this assignment. An otherwise ordinary service can therefore execute as control without a refusal; masking `user@…` does not prevent that service’s activation.
>
>    **Suggested direction:** recognise supported assignment syntax before evaluating the value, and refuse unresolved relevant forms. Include whitespace and continuation cases.
>
> 2. **P307-C2 — High: linked unit contents can escape inspection.**  
>    `update-desk/crates/ud-root/src/separation/systemd.rs:171`
>
>    **Failure scenario:** `/etc/systemd/system/persist.service` links to `/opt/persist.service`, containing `User=update-desk`. The checker examines only the target basename, accepts it, and never examines the destination. Systemd supports such linked unit files outside its search path. A dormant timer-triggered service can consequently survive this check and later execute as control.
>
>    **Suggested direction:** distinguish recognised aliases from linked units, and either inspect their complete supported dependency chain or refuse them. Missing destination evidence must not count as acceptance.
>
> 3. **P307-C3 — High: primary-group checking depends on the first name for a GID.**  
>    `update-desk/crates/ud-root/src/separation/identity.rs:290`
>
>    **Failure scenario:** place `pi-private:x:6:` before `disk:x:6:` and give Pi primary GID 6. The first row is unlisted, has no foreign members, and passes; Pi nevertheless holds the numeric disk group. Likewise, foreign members appearing only under a later alias of Pi’s primary GID escape the private-group check.
>
>    **Suggested direction:** evaluate all names and memberships associated with the numeric GID, or conservatively refuse ambiguous primary-group aliases.
>
> 4. **P307-C4 — High: gshadow group-administrator grants disappear during parsing.**  
>    `update-desk/crates/ud-root/src/separation/identity.rs:193`
>
>    **Failure scenario:** `sudo:*:update-desk-pi:` grants Pi group-administrator authority without listing it as a member. The parser retains only field 4, so the grant produces no additional group. Through the stock `gpasswd` administrator path, Pi can add itself to that group and acquire authority the check missed.
>
>    **Suggested direction:** retain and judge the administrator field alongside membership. Conservatively rejecting Pi’s administration of another group would avoid expanding into a general privilege interpreter.
>
> 5. **P307-C5 — High: an unreadable product denial rule passes the inactive-polkit check.**  
>    `update-desk/crates/ud-root/src/separation/polkit.rs:193`
>
>    **Failure scenario:** the exact product rule is root-owned, `0600`, single-linked, and without ACLs. Root can read its contents, and this metadata predicate accepts it. With a completed transition and inactive authority, the check passes. On activation, unprivileged polkitd cannot read the rule, so the required unconditional Pi denial is absent.
>
>    **Suggested direction:** require a reviewed readable mode/group combination and traversable loading path for polkitd’s actual credentials. Cover activation after an accepted inactive check, not only an already-loaded authority.
>
> 6. **P307-C6 — Medium: a shipped stock template makes the graph check refuse.**  
>    `update-desk/crates/ud-root/src/separation/systemd.rs:200`  
>    `update-desk/crates/ud-root/src/separation/systemd.rs:229`
>
>    **Failure scenario:** `capsule@.service` contains `User=c-%i`. The scan rejects every `User=` specifier outside `user@.service`, including this stock unit. I verified locally that package `systemd 257.13-1~deb13u1`—the recorded capture version—ships it. The positive graph test omits it.
>
>    **Suggested direction:** complete the stock-unit capture and add a narrowly reviewed recognition rule that establishes whether capsule instances can resolve to protected identities. Do not exempt all stock templates indiscriminately.
>
> 7. **P307-C7 — Medium: Unicode whitespace normalization accepts non-equivalent PAM text.**  
>    `update-desk/crates/ud-root-proto/src/fixtures.rs:113`  
>    `update-desk/crates/ud-root-proto/src/fixtures.rs:127`
>
>    **Failure scenario:** prefix a captured PAM directive with U+2003 EM SPACE. `plain()` permits it, and Rust’s `trim()` removes it, so the fixture matches. Linux-PAM does not treat it equivalently. A memory-only probe against local `libpam0g 1.7.0-5` returned success for `auth required pam_permit.so`, but `PAM_PERM_DENIED` for the otherwise identical U+2003-prefixed line. A recognised stack can therefore break the required login/session path.
>
>    **Suggested direction:** restrict normalization to each format’s supported whitespace, or refuse unsupported whitespace before comparison. Checking that the original capture contained none does not constrain future input.
>
> No private addresses, keys, hostnames, or operational identifiers were found in the added fixtures or trial record. Wildcard listen addresses and public standards URLs are appropriate. No files were edited; no root or network operations occurred. The reported full test suite was not rerun.

---

## Part 2 — Responses

Opus 5.5, 2026-11-16, as a Part A rework (Part B still waits). PLAN Task
28b Part 2, Batch 2's *As built (Part A, the P307 fixes)*, has the detail.
The gate stays shut and nothing calls the recognisers.

- **The general lesson (C1, C2, C7):** the recogniser must never read a
  file more loosely than its consumer, so it accepts only a strictly
  canonical subset and refuses the rest, never normalising. Per format:
  - **configuration files** (PAM, NSS, `sshd_config` and the product
    drop-in, login.defs, `pam_env`, `pam_limits`, `pam_group`, logind, the
    unit template and drop-ins, polkit's rules, the D-Bus files): printable
    ASCII, TAB and LF only; no backslash continuation in the `#` and unit
    forms; the kept lines compared with the fixture byte for byte,
    dropping only what the consumer reads as blank or comment. The D-Bus
    activation file now drops blank lines only;
  - **account files:** printable ASCII and LF, a final newline, no blank,
    space-led or `#` line, canonical decimal IDs;
  - **`/etc/locale.conf`:** exactly `KEY=VALUE` lines;
  - **Pi's key file:** one canonical line, single spaces;
  - **query answers** (`sshd -T`, `systemctl show`, `loginctl`, journal,
    `busctl`): exact lines, no control character; `systemctl show` lists
    decoded as systemd prints them (a name with an escape is quoted);
  - **unit files under the scan:** systemd's assignment rules
    (continuation as the raw line's last byte, comments, sections, blanks
    trimmed around `=`), refusing what it cannot classify: a line without
    `=`, a non-ASCII-word key, a blank or comment inside a continuation, an
    escaped or blank-followed trailing backslash, a trailing continuation,
    a malformed section, another whitespace character or U+FEFF.

  The fixtures were regenerated with raw lines by the committed
  `scripts/gen-profile-fixtures.py <capture-dir>`, which reproduces them
  byte for byte, and writes a manifest (each fixture's SHA-256 and its
  own) that `the_fixtures_are_the_generators_output` checks; their
  captured trailing blanks are exempt from whitespace checks by
  `fixtures/.gitattributes`.
- **C1:** `User` is judged on systemd's own key and trimmed value: a
  control spelling refuses, and so does anything but an account name or a
  canonical number, save the two reviewed specifiers. Test:
  `user_assignments_are_read_as_systemd_reads_them` (spaces and TABs
  around `=`, a leading blank, a continuation, quotes, an escaped
  backslash, a missing `=`, a comment inside a continuation, a malformed
  section, U+2003, a backslash then a blank, a BOM, a non-ASCII key, a
  spaced dependency; ordinary forms pass).
- **C2:** every link but a mask is followed, hop by hop, to `/dev/null` or
  a file in the search path, which is scanned; a hop outside the search
  path refuses, a target not read is unreadable, a loop refuses. Test:
  `linked_units_are_followed_or_refused` (your `/opt/persist.service` with
  a timer, a relative two-link chain through `/lib` to a control `User=`,
  an unread target, a loop; a stock chain passes).
- **C3:** groups are judged per numeric GID; a second name for Pi's
  primary GID refuses as ambiguous, and every name counts for
  memberships. Tests in `nss_profile_refuses_other_sources` (your
  `pi-private` before `disk`, and a foreign member under a second name).
- **C4:** `gshadow`'s administrator field is read; Pi administers no group
  and its own group has no administrator. Tests: your `sudo:*:update-desk-pi:`
  and an administrator of Pi's group.
- **C5:** the product rule must be root's, group root, 0644, one link, no
  ACL; and, whatever the authority's state, polkitd's actual credentials
  from the account files must search every directory to each rule
  directory, list each rule directory and read every rule file, by the
  permission bits (an ACL never grants). Tests in
  `polkit_profile_refuses_other_authority`, all on an inactive authority
  that would otherwise pass: your 0600 rule, the rule directory out of
  polkitd's group, `/etc/polkit-1` closed, an ACL, an unreadable stock
  rule, an unlistable rule directory.
- **C6:** `capsule@.service`'s `User=c-%i` is accepted only there, in that
  form, and only while no protected name starts with `c-` (the specifier's
  string can name no other account; the template's other lines were not
  captured and are not relied on). The supplementary grep found every
  stock `User=` a plain name but these two; `stock_systemd_graph_passes`
  now lays out every one of them. Test:
  `capsule_instances_cannot_resolve_to_a_protected_identity`.
- **C7:** answered by the general lesson. A U+2003-prefixed PAM line, a
  respaced TAB and a continuation are refused (`pam_profile_refuses_altered_stacks`).
  The mutation proof showed the byte-for-byte comparison alone refuses the
  U+2003 line; the canonical subset is load-bearing where a consumer ends a
  line the comparison does not (JavaScript at a bare CR or U+2028 inside a
  dropped comment), which `polkit_profile_refuses_other_authority` proves.
- **The P290 §2 ruling**, as far as code can (the VM evidence is recorded
  under E3): root binds its own control group to a control-UID session
  scope, logind's record of that session (the captured fields, and a leader
  that is a root `sshd-session` among the wrapper's ancestors) and the
  scope's properties (captured; lists compared as sets); the scope's file
  must be the captured logind form, with no drop-in and no unit of its name
  elsewhere. Only then, and only there, are its `Wants=`/`After=` on the
  numeric instance not refused. Masks must show the captured masked form
  after the reload (no job, no process, no control group,
  `NeedDaemonReload=no`). Test:
  `the_checking_sessions_own_scope_is_bound_narrowly`. The exemption is
  complete only with 2.9's census (Part B).
- **The escaped spelling** (`user@update\x2ddesk.service`, which the
  supplementary capture shows loads from the template): masked as a
  protected spelling (designer's call), so Batch 3 masks three. Test:
  `the_escaped_spelling_is_masked_too`.
- **Your rulings and limits:** the candidate filter, the designer's calls
  and the two accepted limits stand as you ruled. The generator is now in
  the repository. The wrapper's bytes were measured (`sha256sum` as the
  runner of `cargo run --release -p ud-root --bin ud-root` on the build
  host): `b09aeace…` before Part A, `08831659…` with it (Part A **did**
  change them), `ddaf8b8e…` for the final tree of this rework, the same on
  a second run.
- **Mutation proofs:** 34, each killed by its test, with every file
  restored by hash: 30 for the findings, two for the manifest (a fixture
  edited by hand, the generator edited without regenerating) and two for
  the dependency-link rule.
- **The second supplementary capture** (every stock unit file and link of
  the twelve directories on both families, `capsule@.service`, the escaped
  spelling's masked answer) is folded in: the strict reader and the whole
  systemd check accept every captured stock unit of both families
  (`every_captured_stock_unit_passes_the_strict_reader`, over the tree
  stored as scrubbed test input); `capsule@.service` is now a fixture; the
  escaped spelling's captured masked form replaces the derived one. One
  stock link needed a rule: cloud's netplan generator writes a `.wants/`
  link whose relative target does not exist, while the unit is in the
  vendor directory; a dependency-directory link of that narrow form (its
  target naming the same unit, or its template) is resolved by unit name
  through the search path, as systemd loads it, and anything else keeps
  C2's rule (`dependency_links_resolve_by_unit_name_only_narrowly`).
