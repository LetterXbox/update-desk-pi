# Design study: one structural rule for audit W-M3 (2026-11-15)

A read-only design note by Opus 5.5, through a helper session, written
after review P258. No repository file was edited and nothing was built.
The rule needs Astra's agreement to its wording, and the owner's choice
on decision 63 (§6), before any code is written.

---

Read-only design note (Opus 5.5 helper). No repository file was edited, and
nothing was built or tested. References are to `e7b6a83`. The owner choice
it needs is in §6.

## 1. The rule

**Common cause.** The checker predicts where each payload lands by
walking the disk as it is *before* the install. A route exists whenever
some entry used on that walk can change before dpkg writes the payload.
That happens in one of three ways:

- **(i) dpkg maps the write.** dpkg writes the payload somewhere other
  than its literal path: a conffile through its own link, a diversion, or
  a pending `.dpkg-new` installed at configure time.
- **(ii) The transaction changes the path.** The same transaction
  creates, replaces or removes an entry on the payload's path: a new
  link, a directory replacing a link, a directory with a bad header, or a
  diversion's link.
- **(iii) A non-root account changes the path.** Pi (or any non-root
  account) can change an entry on the path between the check and the
  unpack.

The coordinator's hypothesis is right for P253-C1, P255-C1, P258-C1,
P258-C2 and P251-C5; those are all class (ii). The other routes are (i)
or (iii), or are faults in evaluating those classes. Case fixes kept
failing because each one judged a *particular* changed entry (the new
link's target, then its target directory, then an identical re-ship).
None of them judged the payload's path against *every* changed entry.

**The rule, in one sentence:**

> Before each dpkg phase, every path that phase writes is taken at the
> place dpkg writes it, resolved on the disk as it is, and refused unless
> each entry that resolution uses is protected from non-root change and
> is left as it is by the transaction. The paths cover:
> - each archive entry, at its diversion destination if one applies;
> - each conffile, through its own link;
> - each pending `.dpkg-new`.
>
> The entries used are each component, each followed link, and each
> entry a link target or `..` crosses. Two kinds of entry the
> transaction touches still count as left as it is:
> - a real directory created where nothing was, whose effective owner
>   and mode are protected (header, statoverride, inherited ACL);
> - an entry re-shipped exactly as it already is.
>
> A path that passes is then judged where it lands.

Terms, for the implementation:

- **The disk as it is:** the pre-install filesystem, walked strictly
  through descriptors as now.
- **Protected:** the existing strict-walk test. Root-owned, no access or
  default ACL granting write, and no group or other write unless the
  directory is sticky and the next entry is root's.
- **Left as it is:** no candidate ships an entry of another type or
  target at that path, no diversion moves one there, and no upgraded or
  removed package drops it. dpkg keeps a directory link that resolves to
  an existing directory when a candidate ships a directory there, so
  that counts as left as it is.
- **Judged where it lands:** the existing unit analysis. A unit reached
  through a non-merged link is refused, as now.

## 2. Every recorded route, replayed

"Used entry" means an entry in the payload's resolution trace. Every row
ends refused.

| Route | What the rule sees | Refused because |
|---|---|---|
| W-M3 original: `./var/run/systemd/system/x.service` | The trace uses `/var/run`, a root link left as it is. It lands in `/run/systemd/system` | It lands near units through a non-merged link, so it is judged where it lands (refused, as now) |
| P247-C1: A ships `/opt/view -> /`; B ships `/opt/view/etc/systemd/system/x` | B's trace uses `/opt/view`, which A creates as a link | A used entry is created by the transaction (not a protected directory) |
| P247-C2: a conffile linked to a unit file | Write place = through the conffile's link: a unit file | Judged where it lands (near units through a link) |
| P247-C3: Pi swaps `/opt/app/staging` for a link | The trace uses `/opt/app`, writable by Pi | A used entry is not protected |
| P247-C4: a local diversion to `/etc/systemd/system/x` | Write place = the diversion's destination | Judged where it lands |
| P249-C1: A creates `staging` at 0777 or under a default ACL; B beneath; Pi adds `slot` | The trace uses absent `staging`, which A creates | The created directory's effective mode or inherited ACL is not protected |
| P249-C2: configure-only repair through a linked conffile | The configure phase writes the conffile through its link | Judged where it lands |
| P249-C3: a diverted relative link `/etc/alias -> systemd/system`; B beneath | B's trace uses `/etc/alias`, which the transaction creates (a diverted link) | A used entry is created by the transaction |
| P251-C1: a statoverride `#1000 … /./opt/app/staging` | The created directory's effective owner (dpkg's key) is 1000 | A created used entry is not protected. Needs the correct dpkg key, as built |
| P251-C2: a drop-in directory shipped at 0777; B beneath | The trace uses the created `demo.service.d` | A created used entry is not protected (every shipped directory counts) |
| P251-C3: a pending `demo.service.dpkg-new` | The configure phase writes it at the conffile destination, a unit file | Judged where it lands. Refused, as built, rather than analysed |
| P251-C4: `/opt/alias -> /opt/staging/slot/../../systemd/system`; A creates 0777 `staging` | The trace includes `/opt/staging`, despite the `..` | A created used entry is not protected |
| P251-C5: A `/opt/a -> /etc/demo-base`, B `/opt/b -> /opt/a/../systemd/system`, C `/opt/b/x` | C's trace uses `/opt/b`, which B creates | A used entry is created by the transaction. **This refuses the class decision 63 accepted (§6)** |
| P253-C1: a dangling `/opt/staging` replaced by A's directory; B beneath | B's trace uses `/opt/staging`, a link that A replaces with a directory | A used entry is replaced by the transaction |
| P255-C1: A `/opt/demo-current -> /var/lib/demo-state` (Pi's); B beneath | B's trace uses absent `/opt/demo-current`, which A creates | A used entry is created by the transaction |
| P258-C1: the same, the target root 0755 with a Pi-owned `user/` | B's trace uses `/opt/demo-current`, created by A | A used entry is created by the transaction. The target's subtree is never needed |
| P258-C2: `/opt/current -> /opt/staging/../demo-state`, A replaces dangling `/opt/staging` with a directory | B's trace uses `/opt/current` (re-shipped identically, so left as it is) and `/opt/staging` (replaced) | A used entry is replaced by the transaction |

The rule is order-free, so dpkg's unpack order does not matter. It
judges the before state and forbids any used entry to change, so no
intermediate state can differ for the paths it lets through.

## 3. Fixes that become redundant, and code that can go

Redundant under the rule:

- **c70e727, P255-C1, and its on-disk exception.** `Lander::judge_link`'s
  target-directory trust and `on_disk()` (resolve.rs:554–636). A payload
  beneath a new link is refused anyway, so a new link's target no longer
  matters. An identical re-ship is "left as it is" in the change set, not
  an exception inside `judge_link`.
- **The P247-C1 refusal of new links leading near units.** The rest of
  `judge_link` (`near_units(to)` for links outside the unit directories),
  and the `Kind::Symlink` branch of `lands_elsewhere`
  (check.rs:1020–1028). Links *on* the search path keep the layout's
  alias and enablement rules; that is systemd semantics, not placement.
- **The P249-C3 diverted-link judge.** The `judge_link(&v.to, …)` call in
  the diversion loop (check.rs:1241). A diverted link becomes a created
  entry at its destination.
- **The separate "shipped vs traversed" pass and the P253-C1 special
  case.** These fold into the single change-set check. The
  header/statoverride trust of created directories stays as the one
  allowed kind of creation. The P253-C1 replacement case is refused by
  the "replaced" clause, without needing the header at all.

Estimated deletion: about 90 lines in `resolve.rs` (`judge_link`,
`on_disk`, part of the doc) and about 25 in `check.rs`. The
`p247_c1`, `p249_c3`, `p253_c1` and `p255_c1` tests stay, but refuse at
a different path (the payload or the changed entry, instead of the
link), so their expected paths change.

Kept: the strict descriptor walk; the complete trace (P251-C4,
P253-C1); dpkg's statoverride key (P251-C1); conffile dereferencing
(P247-C2); pending `.dpkg-new` (P251-C3); diversion destinations
(P247-C4); and the configure-phase conffile sets (P249-C2). These define
*where* writes land, or *whether* an entry is protected.

## 4. Read-only scan (this Debian 13 host)

Sources were dpkg's `*.list` files (953 packages, 99,141 listed paths)
and `lstat` of the disk. Nothing was written.

Proxy: a plausible upgrade re-ships the installed file list with the same
types. The archives are not on disk, so their headers are proxied by disk
state, as in P249.

**Upgrades.** The rule refuses only if a written path uses an entry the
transaction changes, or an unprotected entry. On this host that would
refuse **0 upgrades**:

- 5,958 listed links, 79 of them to directories, and **none dangling**.
  So there is no P253-style replacement in ordinary upgrades.
- **No listed path lies literally beneath any listed directory link.**
  That covers `/lib`, `/bin`, `/sbin`, `/lib64`, `/var/run`, `/var/lock`
  and the `/usr/share/doc/<pkg>` links. Debian 13 packages ship under
  `/usr`, so nothing is written through the merged-`/usr` links.
- **Merged `/usr` and base-files:** base-files ships `/lib`, `/bin`,
  `/sbin`, `/lib64`, `/var/run` and `/var/lock` as links. An upgrade
  re-ships them identically (left as it is). A bookworm-era package that
  still lists `/lib/…` paths would be unchanged for the same reason.
- **Alternatives:** the `/etc/alternatives` links are made by
  `update-alternatives` in maintainer scripts, not shipped. They lead to
  files, so nothing is written beneath them.
- **Unprotected directories:** the 10 untrusted packaged directories (P249
  scan: `/tmp`, `/var/tmp`, the postgres directories, …) have no
  packaged path beneath them. No default ACL was found on the 9,521
  directories along packaged paths.

**First installs.** A first install is refused when a package ships a
link and payload beneath it, or a dangling link. **No installed package
lists a directory link together with paths beneath it**, so 0 would be
refused if installed fresh.

**Not established by the scan:**

- an upgrade whose new version *drops* a link or directory that other
  payload paths use, which counts as a change;
- an upgrade that changes a link's text.

Both need the candidate archives. Expect them to be rare, and they are
reported by path when they happen.

## 5. Cost and residuals

**Code:** roughly 80–120 new lines, against about 115 deleted.

- **A change set**, keyed by resolved path. It is built from structures
  that already exist:
  - every candidate's directory and link entries (already kept by name);
  - diversion destinations (`dpkg::diversions`);
  - installed links and directories that a candidate drops: the installed
    lists of upgraded or removed packages, minus the candidate's entries,
    typed by `lstat`. The installed lists are already read; the filter
    must also keep links and directories.
- **One check:** every entry in `Traversed` (already complete since P251
  and P253) is looked up in the change set. Allowed are a created real
  directory where nothing was, with a protected header (the existing
  `shipped` and `archive_dir_trusted` code), and an identical re-ship
  (type, link text, root-owned). Anything else refuses, naming the
  changed entry. The trace must come only from walks of written paths,
  never from walks of link targets.
- **Reused as they are:** the strict walk, `Trust`/`replaceable`,
  `Traversed`, `shipped`, `dir_override`, conffile and diversion
  handling.

**Residuals,** the ones Astra stated:

- maintainer-script effects, including a `preinst` diversion and
  `update-alternatives`;
- links root processes create after the check;
- decision 45's accepted systemd timing effects;
- the first-install and drop-a-link limits in §4.

The guarantee is only as good as the change set's completeness: every
dpkg-visible namespace change of the phase must be in it. The phases are
the archive unpack, diversions, and removal of an upgraded package's
dropped entries.

## 6. Relation to owner decision 63

**Plainly: yes.** The rule's clause "each entry the resolution uses is
left as it is by the transaction" *is* Astra's P251 refusal clause
("transaction-induced path changes that the checker does not model are
unsupported and refused before dpkg runs"). The only path changes it
models are new protected directories and identical re-ships, and it
refuses every other change.

So it **refuses P251-C5**, which decision 63 chose to leave as a known
limit. That costs nothing on this host's packages (§4), but it reverses
what the owner chose, so it needs the owner's approval.

A weaker rule that keeps decision 63's limit cannot be sound cheaply.
P255-C1 and P258-C1/C2 each have one package change (a new link, or a
directory replacing a link) with Pi's redirect beyond it. Telling that
apart from C5 (package links alone) needs the checker to *model*
resolution through the new entries: an overlay of the transaction's
links and directories, branching per changed entry over its before and
after states, because dpkg's order is not fixed.

That modelling would close C5 too, so it is not a way to keep the limit
either; it is the expensive alternative. The other routes:

- **R (§1):** refuse; small; replaces the case fixes.
- **R-model:** resolve every written path through each before/after
  combination of the changed entries it uses, and judge each landing
  strictly. It is sound, and it accepts the packages R would refuse on a
  first install. It is several hundred lines, plus tests, and it is new
  logic of the kind each round has broken.

**Recommendation:** R. Ask the owner to amend decision 63 so that
composing package links are refused rather than left as a limit. The
scan shows no ordinary package on this host is affected.

## Scan method

The scan was a Python script run with `python3 -I`. It read only
`/var/lib/dpkg/info/*.list` and `lstat`/`readlink` of the listed paths,
and was deleted after use.
