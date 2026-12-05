# GPT-6 Astra review P89: re-review of the owner-input design

- **Review:** GPT-6 Astra, round P89 (2026-10-29), in its own worktree,
  of the design revision after review P88
  (`git diff 3eec125..bd6e561 -- update-desk/docs`, read with the whole
  design).
- **Verdict:** changes required: four High, four Medium and one Low
  finding. P88-C5, C6, C9, C10 and C11 were judged resolved; P88-C1, C2,
  C3, C4, C7 and C8 partly. No private detail was found. The owner
  choices Q1 to Q6 were not judged.
- **Responses:** Opus 5.5, in the commit that adds this file, which
  revises DESIGN 3.7, 5.6, 5.7 and 7.8, REQUIREMENTS (one clarifying
  sentence), and PLAN Tasks 20b, 21b, 21d, 21c and 22.

Part 1 reproduces the review text unchanged, except that line breaks are
written as backslashes.

---

## Part 1 — Review text (P89)

> **CHANGES REQUIRED. Blocking findings remain for Tasks 21b, 21d and 21c.** Q1–Q6 remain undecided; I have not selected or endorsed any option.
>
> P88-C5, C6, C9, C10 and C11 are resolved. P88-C1, C2, C3, C4, C7 and C8 are only partially resolved, as detailed below.
>
> 1. **P89-C1 — Medium — DESIGN 3.7, 3.7.4 and 5.6 A8 versus 3.3: the definition of verified evidence still contradicts accepted design.**\
>    The revision says registry `[version.*]` probes are the *only* source of `verified` evidence. Section 3.3 also admits owner-trusted custom commands, service HTTP version endpoints and local image digests. Following the new wording would disable previously accepted verification paths.\
>    **Fix:** preserve all existing 3.3 sources and say specifically that the new metadata readers do not produce `verified` evidence. Correct A8 accordingly. This does not require an owner decision.
>
> 2. **P89-C2 — High — DESIGN 3.7.0 versus 3.7.3; PLAN Task 21c: APT reads bypass the new read contract.**\
>    Section 3.7.0 applies descriptor-relative, contained reads to every file-based reader and explicitly forbids fallback to path-based `find`. Section 3.7.3 nevertheless requires `find -L` and recursive `grep` over `/etc/apt`. A symlink can take those scans outside the configured root; substitution of a special file can also defeat the regular-file contract. The proposed fake-transport tests cannot establish containment.\
>    **Fix:** implement these scans through Task 21d’s helper, with explicit authorized roots and handling of external configuration links. Alternatively, specify a justified, bounded exception and its security contract. Add real-filesystem substitution tests.
>
> 3. **P89-C3 — High — DESIGN 3.7.3; PLAN Task 21c: lists evidence does not establish that the success stamp covers the current indexes.**\
>    The “lists identity” hashes names, types, sizes and modification times, not contents or replacement identity. More importantly, an index installed during a later failed refresh can retain an upstream modification time older than the previous success stamp. Once that refresh ends and `partial/` is empty, both scans can agree and all stated conditions can pass, although the stamp does not certify the current package universe. A zero simulation can therefore receive an unsupported *No newer*.\
>    **Fix:** define evidence that binds successful refresh completion to the actual index generation, or conservatively refuse *No newer* when that association cannot be established. Test a failed partial refresh with preserved index mtimes and an unchanged success stamp, rather than only visibly changed scan output.
>
> 4. **P89-C4 — High — DESIGN 5.7; PLAN Task 21b: `/proc/self/fd` alone does not establish SQLite descriptor binding.**\
>    Passing `/proc/self/fd/<root>/desk.db` to SQLite is not equivalent to making SQLite perform descriptor-relative opens. SQLite’s Unix VFS performs pathname resolution; the design does not establish that the descriptor spelling survives that resolution for the main database and side files. An ancestor replacement between resolution and opening can therefore defeat the claimed binding.\
>    **Fix:** specify and verify the VFS/opening mechanism that preserves the binding. The ancestor-swap test must exercise the actual SQLite connection and WAL/SHM operations at this boundary, not merely ordinary `openat` calls.
>
> 5. **P89-C5 — High — DESIGN 5.7: the no-database branch leaves destination side files unchecked.**\
>    The creation sequence checks side files belonging to the private temporary database. The checks for `desk.db-wal`, `desk.db-shm` and `desk.db-journal` are specified only when the main database already exists. If `desk.db` is absent but an orphan side file remains, publishing the new main database can pair it with unchecked recovery state or a nonregular side file.\
>    **Fix:** inspect the final database namespace under the instance lock before publication. Refuse orphan destination side files without modifying them, and test each side-file type with an absent main database.
>
> 6. **P89-C6 — Medium — DESIGN 5.7; PLAN Task 21b: existing-state identity enrollment is unspecified.**\
>    Existing installations predate the new pinned root identity. The design requires checking that identity before migrations, but supplies no rule for a legitimate database that lacks it. Implementers must either reject existing installations or invent an enrollment path that could weaken copied-state detection.\
>    **Fix:** distinguish missing identity on a recognized legacy schema from mismatched identity on an enrolled schema. Specify the validation, enrollment transaction and restart behavior—or explicitly document refusal and a recovery procedure. Add legacy-state tests.
>
> 7. **P89-C7 — Medium — DESIGN 3.7.1: the two vendor-ownership rules disagree.**\
>    The per-record rule requires a complete cask index and valid receipts and app lists for every cask. The inventory rule instead requires a complete **formula** inventory and “every cask is certain.” A cask without a receipt may retain its installed version while ownership is unverified; the inventory rule can consequently label an unclaimed bundle *vendor*. A missing cask root also must not pass through a vacuous “every cask” check.\
>    **Fix:** use one shared ownership predicate requiring complete cask coverage and validated ownership metadata. Test missing Caskroom, receiptless installed casks and malformed app lists.
>
> 8. **P89-C8 — Medium — DESIGN 5.6 B3; PLAN Task 22: the Homebrew contract-test gate is not scoped to the implementation it certifies.**\
>    The revision improves source binding, but “a recorded contract test passes” has no declared Homebrew version, resolver revision, platform coverage or invalidation rule. A successful formula test on one installation could unlock a different Homebrew release or cask resolver whose cache behavior differs.\
>    **Fix:** define the supported resolver/version/platform matrix and bind approval eligibility to that contract. Unsupported or changed resolver identities must remain unavailable until reviewed. Cover formula revision handling, casks and cache selection. This blocks enabling `brew_upgrade`, not the earlier read-only tasks.
>
> 9. **P89-C9 — Low — DESIGN 7.8; PLAN Tasks 20b, 21d and 22: dependency references remain inconsistent.**\
>    Section 7.8 still makes remote file exploration depend on Task 22; Task 22 attributes shared receipt checks to Task 21b, although they now belong to 21d. Task 21d requires staging while the general staging operation remains scheduled in Task 22. An implementer following these references can defer a required prerequisite or duplicate it.\
>    **Fix:** update the references and explicitly identify the helper-staging primitive delivered in 21d, distinguishing it from Task 22’s update-artifact staging.
>
> The intended order **21b → 21d → 21c → 22**, with **21a pending**, is otherwise coherent. Moving `multiple_kegs_need_opt_link` to Task 22 resolves P88-C11.
>
> I found no concrete private hostname, credential, operational identifier/count or private deployment path in the reviewed additions. Review was read-only, confined to the worktree, with no network requests.

---

## Part 2 — Response matrix

| # | Finding | Response | Status |
|---|---|---|---|
| P89-C1 | The revision called registry probes the only source of `verified` evidence | Agreed. 3.7, 3.7.4, 5.6 A8 and decision row 21 now keep every source 3.3 lists: a registry program, an owner-trusted custom command, a service's version endpoint and a local image digest. They say only that the new readers add no `verified` source. REQUIREMENTS gains one sentence giving the read rule the same scope. | Resolved |
| P89-C2 | APT scans used path-based `find` and `grep`, outside the read contract | Agreed. 3.7.3 opens `/etc/apt`, `/var/lib/apt/lists` and `/var/lib/apt/periodic` as roots, and reads them under 3.7.0, locally or through the helper. Stamps are read with `fstatat`, and lists and settings by descriptor enumeration. `#include` is a capped literal search per file. A link under `/etc/apt` is never followed by path. Its text is read, and it is resolved only into an external link root the owner configures (default `/usr/share/keyrings`), through that root's descriptor. Any other link makes the scan incomplete. 3.7.0 lists the helper requests this needs. Task 21c adds real-filesystem tests for links, special-file swaps and replaced entries. | Resolved |
| P89-C3 | The success stamp did not prove that it covered the current indexes | Agreed. The binding uses change time, which no unprivileged call can set. The stamp time is the stamp's change time, and a stamp whose modification time is later than its change time counts as missing. *No newer* now needs every entry of the lists root and `partial/`, and both directories, to have a change time no later than the stamp's. An index installed by a failed refresh after the stamp therefore blocks *No newer*, even with an older modification time. The lists identity adds change time and inode, so a replaced file changes it. 3.7.3 explains why a successful refresh satisfies the rule. Refreshes that touch no stamp now fail closed, and the host-setup requirement says so. Task 21c tests the reviewer's case on a real filesystem. | Resolved |
| P89-C4 | `/proc/self/fd` did not bind SQLite's opens to the descriptor | Agreed, and confirmed in the bundled SQLite 3.53.2: `unixFullPathname` replaces each symlink component with the link's text, and `HAVE_READLINK` and `HAVE_LSTAT` are defined on every Unix build. 5.7 now specifies a VFS shim that delegates to the `unix` VFS, but returns the name from `xFullPathname` unchanged and refuses any other prefix. The `unix` VFS names its side files by suffix, and fsyncs the directory by opening the name's parent, so every open goes through the magic link. `/proc/self/fd/<root>` must match the held root, and `sqlite3_db_filename` must keep the descriptor form. The ancestor-swap test uses the real `Store`, with a write, a checkpoint and a second connection, and checks that a decoy tree is unchanged. | Resolved |
| P89-C5 | With no database, the destination's side files were not checked | Agreed. A new first step runs under the instance lock: if `desk.db-wal`, `desk.db-shm` or `desk.db-journal` exists, of any type, startup is refused, the file is named, and it is not touched. The same-user residual window is stated. Task 21b tests each name as a regular file, a symlink and a FIFO. | Resolved |
| P89-C6 | Existing installations had no enrollment rule | Agreed. The identity arrives in migration 0023. An older schema with a valid marker migrates and enrolls in one transaction under `BEGIN IMMEDIATE`, and Settings shows the enrollment. A schema at 0023 or later without the row is refused, and so is a mismatch. An offline `update-desk state adopt` records a new identity after a restore or move, and holds every non-terminal batch. The residual is stated: a legacy copy enrolls wherever it first starts. The identity uses the filesystem ID where it is not zero, because some device numbers change at boot. | Resolved |
| P89-C7 | The two vendor-ownership rules disagreed | Agreed. One predicate, `cask_ownership_certain`, serves both the record and the listing. It needs a real Caskroom, a complete index, every cask installed, a valid receipt for every cask, and every app list parsed. A receiptless cask keeps its version but fails the predicate. The formula condition is gone. Task 21d tests a missing Caskroom, receiptless casks, malformed app lists and agreement between the two uses. | Resolved |
| P89-C8 | The contract-test gate had no scope | Agreed. B3 defines the resolver identity. It is the Homebrew release tag, read from git references without running `git` or `brew`, with `HEAD` required to equal a peeled tag. It also includes the macOS major version, the architecture, the kind, and the cache file. A supported matrix in the registry holds exact identities, each with its contract-test record. The record covers version and revision-only bumps, casks, cache selection and a stale cache. Other identities read *not approvable*, and preflight rereads the identity. `version :latest` and `auto_updates` casks are not approvable. Review states the trade-off. This gates Task 22 only. | Resolved |
| P89-C9 | Dependency references were inconsistent | Agreed. DESIGN 7.8 (three places), PLAN Task 20b and Task 22 now point to Task 21d. Task 21d names the primitive `Transport::stage_helper` and distinguishes it from Task 22's per-item artifact staging and its lifetime rules. | Resolved |

**Mutation notes.** Documents only; no code changed in this round.

**Verification.** `git diff --check` passes. The new text was searched
for private hostnames, paths, account names and catalog identifiers, and
none was found.
