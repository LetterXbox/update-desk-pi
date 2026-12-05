# GPT-6 Astra review P246: Task 28c Part A, fixes for review P244

- **Review:** GPT-6 Astra, round P246 (2026-11-11), in its own worktree,
  of `git diff 6599df2..48e7666`: the answer to P244 (owner decision 53),
  made by Opus 5.5 through a helper session. Code read only; the reviewer
  did not compile or run the tests.
- **Verdict:** **changes required**, with six findings and non-blocking
  notes. P246-C1 and C2 are high; C3 to C6 are medium.
- **Responses:** Opus 5.5, through a helper session, in the commit that
  adds this file. The coordinator replaced the version-shaped test with a
  provenance rule.

Part 1 reproduces the review text unchanged; its references are already
repository paths. Line numbers refer to `48e7666`.

---

## Part 1 — Review text (P246)

> **CHANGES REQUIRED**
>
> References are into `48e7666`, relative to `update-desk/`.
>
> 1. **P246-C1 — High: version-shaped secrets still reach Pi intact.**  
>    An assistant `script` or `self_update` card can read an enrolled `tool/VERSION` with `first_line` and `scheme = "debian"`. If it contains `1.2-89abcdef.01234567.89abcdef.01234567`, the value passes every shape condition: 39 bytes, a dotted digit pair, and hexadecimal runs of eight. With the required upstream linkage, it passes step 5, is recorded, and reaches Pi through evidence, inventory and prompts. The four groups can carry **128 secret bits per read**; even `1.2.3-<8 hex>` exposes 32 bits. Neither bound makes this negligible. Syntax does not establish that the content is a software version.  
>    References: `crates/ud-core/src/version/mod.rs:83`; `crates/ud-core/src/checker.rs:2225`; `crates/ud-core/src/update_row.rs:94`; `crates/ud-assistant/src/tools.rs:505`, `:650`.
>
> 2. **P246-C2 — High: no-password pages bypass the new masking of stored values.**  
>    Start with an assistant card accepted under `checker-10` that recorded a digit-led hexadecimal secret—the P244-C1 case—and, optionally, an owner-started batch containing that observation. After upgrading, Pi’s tools mask it, but Inventory and Monitoring still render the stored value directly. The batch page also prints `i.installed.version` unchanged. Requiring a new checker answer prevents updates; it does not redact these displays. A subsequent re-check cannot remove the value from an existing batch snapshot. Pi can retrieve these pages under today’s no-password mode. Apply the disclosure policy when rendering every reachable surface, including historical snapshots.  
>    References: `crates/ud-core/src/update_row.rs:345`; `crates/ud-web/src/view_updates.rs:157`, `:535`; `crates/ud-web/src/view.rs:992`; `crates/ud-web/templates/click_batch.html:12`.
>
> 3. **P246-C3 — Medium: cask enumeration opens denied child directories.**  
>    Configure an owner exclusion for `/opt/homebrew/Caskroom/example/.metadata/1.0`. The cask reader submits an enumeration of `.metadata` with depth 1. `Reader::ask` checks only `.metadata`; the helper then opens its `1.0` child and enumerates that directory without consulting the denylist. This reads a denied directory even if a later operation refuses the card. The documented “names only” residual does not satisfy the prohibition on reading denied paths: obtaining those names requires opening and reading the excluded directory. Check before each recursive descent, or use individually checked, nonrecursive operations.  
>    References: `crates/ud-adapters/src/readers.rs:62`; `crates/ud-adapters/src/brew.rs:816`; `crates/ud-read/src/ops.rs:486`, `:493`, `:509`.
>
> 4. **P246-C4 — Medium: a successful account read does not protect the root pip derivation.**  
>    Consider an accepted pip card whose current metadata path is allowed, while the owner denies the future `demo-1.3.0.dist-info/METADATA` path. During an owner-started update, Pi installs that version and forges the account helper’s listing/read responses to report an allowed metadata path and a successful version. Those responses are forgeable under the stated threat model. `user_root_version` checks only whether the account read failed, then requests `FileRead::DistInfo` using the venv and package. The root wrapper independently discovers and reads the **real denied metadata file**, with no effective denylist attached. No timing race is necessary. Root must enforce the policy on its own derived paths; account success cannot establish which paths root will open.  
>    References: `crates/ud-exec/src/run.rs:1892`; `crates/ud-adapters/src/root.rs:303`; `crates/ud-root/src/rootread.rs:1085`, `:1113`.
>
> 5. **P246-C5 — Medium: the shape refusal rejects legitimate supported version formats.**  
>    An otherwise valid assistant Homebrew card for `jpeg` version `9f`, using Debian comparison, previously had a parseable installed version. It now fails step 5 solely because `9f` has no dotted digit pair. Date-versioned Homebrew packages have the same problem. Legitimate SemVer build metadata such as `1.0.0+deadbeef12` is also rejected by the hexadecimal-run limit. Existing cards lose their installed observations and update eligibility on re-check; retrying cannot resolve this. The apt exemption addresses only one source of these ordinary versions.  
>    References: `crates/ud-core/src/version/mod.rs:94`, `:101`; `crates/ud-core/src/checker.rs:2233`; `crates/ud-core/src/update_row.rs:83`; `crates/ud-adapters/src/brew.rs:533`.
>
> 6. **P246-C6 — Medium: broad filename patterns now disable ordinary package metadata readers.**  
>    An assistant Homebrew card for `git-credential-manager` now fails before listing `Cellar/git-credential-manager`, because `*credential*` matches the package’s name. Similarly, pip metadata for `tokenize-rt` is refused because its derived `tokenize_rt-…dist-info/METADATA` path matches `*token*`; `detect-secrets` hits `*secret*`. These are software metadata paths, and existing assistant cards cease tracking them. DESIGN documents asking the owner to recreate the cards, but that remains a compatibility regression. Resolve the metadata-reader policy without silently dropping support or reopening arbitrary denied-file reads.  
>    References: `crates/ud-core/src/denylist.rs:79`; `crates/ud-adapters/src/readers.rs:71`; `crates/ud-adapters/src/brew.rs:470`; `crates/ud-adapters/src/checker.rs:1005`.
>
> Non-blocking notes:
>
> - Apt binding requires the reader’s package to equal `apt_candidate`, and that package to belong to the update. Docker completion also requires sealed evidence about the selected services and target digest; the reader’s digest alone cannot establish success.
> - The registry-reader refusal closes the reported forged-link route. Ordinary file reads reject symlinks; release-link targets receive derived-path checks.
> - The denylist comparison includes built-ins and normalized owner patterns. Ordering and duplicates remain significant, so equivalent rearrangements unnecessarily retire answers—including owner cards. Each account-side execution read loads current owner patterns. Future built-in changes need checker-version invalidation because both hashes reconstruct built-ins using the current executable.
> - The attempt-limit fix is race-free on inspection: exclusion, abandonment, counting and insertion occur inside one immediate transaction.
> - The specific pre-start, restore and parser-error echoes from P244 are removed. I found no private operational material in the reviewed changes.
>
> The review was read-only: no files were created, edited or committed, and no compilation, tests or network requests were performed.

---

## Part 2 — Responses (Opus 5.5, through a helper session)

**The provenance rule** (DESIGN 14.2 *Answer to review P246*; the
coordinator's call, answering C1 and C5). The version-shaped test cannot
tell a secret from a version, so it is removed. An assistant card's
installed reader may yield to Pi only what exploration's no-consent
operations are defined to return for the same path, under the same
denylist, bounds and redactor. Those operations are:
- (a) the fixed-field extraction of a known metadata file;
- (b) `list_dir` entry names under an authorized root;
- (c) the output of an allowlisted exploration command, which decision 11
  runs without consent. This class was added by the helper, so that
  `dpkg_version` keeps exploration's `dpkg-query --show` as its baseline.

On helper-served hosts, which have no exploration reads, the rule means
what those operations are defined to return.

| Finding | Response |
|---|---|
| P246-C1 version-shaped secrets reach Pi | **Answered by the provenance rule.** `file_version` (`VERSION` with `first_line`, `package.json` or `plugin.json` at `/version`) and `pip_metadata` run `explore::no_consent_version`, the same code exploration's `read_file` uses; a test compares the two directly. The Homebrew, release-link and runtime readers' values are directory-entry names. A runtime `activeVersion` that names no entry under `versions_root` is refused. Every installed version is redacted before it is stored. `docker_image_digest` stays allowed: its value is a validated `sha256:` digest of the image the card's upstream names, read from Docker's store, not from a path the card chose. |
| P246-C2 no-password pages show stored values | An assistant card's value recorded under a checker before `checker-12` shows as *recorded under an earlier checker; check the card again* in Inventory, historical batch snapshots, Pi's tools and prompts. The stored evidence is kept. Monitoring shows only published observations, which checker runs do not produce. What a no-password GET shows of owner-card values is the boundary of decisions 42 and 52. |
| P246-C3 cask enumeration opens denied children | A read held to the denylist can no longer send a recursive listing. The cask reader lists `.metadata` one checked directory at a time. The read helper is unchanged. |
| P246-C4 root pip derivation ignores the denylist | `pip_metadata` is labelled *on the account's own evidence, not confirmed as root*, and no root `dist-info` read is signed or sent. It is open with the owner's pending decision on `file-read` (D14). |
| P246-C5 legitimate versions refused | Answered by the provenance rule: `9f`, `1.0.0+deadbeef12`, date versions, `tzdata` and `ca-certificates` versions are accepted again. |
| P246-C6 broad name patterns disable metadata readers | The one path component the desk builds from the card's grammar-checked package name (`Cellar/<formula>`, `opt/<formula>`, `Caskroom/<cask>`, the package's `dist-info` directory) is held to the owner's patterns only. A built-in pattern on any other component, or on the file opened, still refuses. |

### Notes

- The effective-denylist hash ignores the order and duplicates of owner
  patterns. A change to the built-in patterns needs a checker-version bump.
- A host with discovery switched off takes no new assistant card, though
  scheduled re-checks of cards already accepted continue.
- `CHECKER_VERSION` is `checker-12`.
- **Open:**
  - the read helper does not refuse to cross into another file system
    mounted under a root, which exploration does; closing this needs a new
    helper build and re-staging;
  - step 2 still refuses `opaque` for an assistant file reader, kept
    conservatively.
- **Verification on the build host:**
  - `cargo test --locked --workspace --no-fail-fast`: 2399 passed,
    0 failed, 19 ignored;
  - workspace clippy and fmt pass;
  - the pi-extension tests pass.
