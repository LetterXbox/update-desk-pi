# GPT-6 Astra review P8: findings and the response

- **Review:** GPT-6 Astra, round P8 (2026-10-26), verifying the code
  answers to P7 ([astra-p7.md](astra-p7.md)).
- **Reviewed:** through `64168f2`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** code changes required: 7 Important (C1–C7) and 1 Minor (C8).
  No Critical findings. P4's design acceptance for Task 20a stands.
- **Response:** the owner's **decision 14** (DESIGN section 13), implemented
  in the commit that adds this file. It replaces the approach that P2 to P8
  reviewed, so the eight findings are not answered one by one (Part 2).
- **Scope exception, as disclosed by the reviewer:** "two harness-required
  skill instruction files under `~/.codex` were read. No credential, cookie
  or key material was read." The brief forbids reading anything under
  `~/.codex`. The read was driven by the review harness, not by the review,
  and touched no credential material. It is recorded here so it is not lost.

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references, or removed where
they pointed at reviewer scratch files; nothing else is changed.

---

## Part 1 — Review text (P8)

> **P8: changes required. Seven Important findings and one Minor finding; no Critical findings.** The repository is unchanged.
>
> P7 dispositions:
>
> - **C1 — Partially resolved.** The original `.pth` import and `usercustomize` fixtures now fail closed. The new exceptions and hook detection still permit incorrect certainty.
> - **C2 — Partially resolved.** Ordinary unpacked eggs work; additional layouts still silently lose metadata.
> - **C3 — Resolved for metadata suffixes.** The original `.DIST-INFO` fixture passes. Case handling of the separate `EGG-INFO` marker remains incomplete.
>
> All findings below are in `update-desk/crates/ud-core/src/templates.rs:1090`, which stores the Python reader on one physical line. Function names identify the relevant section.
>
> 1. **P8-C1 — Important: recognised hook syntax does not establish harmless behaviour.**
>    **Location:** `templates.rs:1090`, `harmless()`, `nspkg()`, `hook()`.
>
>    Synthetic modules named `_virtualenv`, `_distutils_hack`, and `apport_python_hook` each changed `sys.path` during normal startup. The corresponding allowlisted import or stock Debian `sitecustomize` remained accepted. Each reproduced **normal Python: 99.0; application probe/discovery: 1.0**, with no incompleteness flags.
>
>    The namespace recogniser also permits a native extension to be selected by `PathFinder.find_spec()`; creating that module can execute its initializer and change paths. Its unrestricted module/attribute names additionally accept `setattr(sys.modules['sys'], 'path', m)`. That fixture broke normal startup while the reader reported a certain version.
>
>    **Suggested fix:** fail closed unless the relevant module identities, loader behaviour and effects are established without execution. Matching statement syntax or hashing only the importing file is insufficient.
>
> 2. **P8-C2 — Important: ignored hook exceptions change `.pth` path processing.**
>    **Location:** `templates.rs:1090`, `nspkg()`, `pth()`.
>
>    Python stops processing the remainder of a `.pth` file when an import line raises. The reader skips recognised lines and continues.
>
>    A namespace template referring to a missing namespace, a missing `_virtualenv`, and an accepted namespace-template subsequence all reproduced **normal Python: 1.0; application: 99.0**, because the reader included the subsequent path line.
>
>    Extra statements, reordered statements and tested anchoring attacks were rejected. However, `nspkg()` accepts incomplete subsequences, and even a complete template can raise.
>
>    **Suggested fix:** account for exception-dependent path processing. If successful completion cannot be established safely, mark precedence uncertain rather than accepting subsequent paths as certain.
>
> 3. **P8-C3 — Important: the source hash does not validate executed `sitecustomize` bytecode.**
>    **Location:** `templates.rs:1090`, `hook()`.
>
>    In a scratch interpreter layout, `sitecustomize.py` contained the exact allowlisted Debian bytes, while its valid unchecked-hash cache contained a path-changing hook. Normal Python used the cache and selected **99.0**; the application reported **1.0**, with all completeness flags clear.
>
>    **Suggested fix:** include executable cache selection in the trust decision, or fail closed when the source hash cannot establish the code normal Python executes.
>
> 4. **P8-C4 — Important: hooks inside later archive roots escape global uncertainty.**
>    **Location:** `templates.rs:1090`, `hook()`, `dists()`.
>
>    A `.pth` path added a ZIP containing `usercustomize.py` after a directory containing `demo-pkg 1.0`. The hook prepended the **99.0** directory during normal startup. `hook()` skipped the ZIP after `scandir()` failed, and version mode returned **1.0** before encountering that archive.
>
>    Discovery eventually recorded `unreadable: 1`, but retained the incorrect **1.0** version already emitted.
>
>    **Suggested fix:** unresolved hook-bearing search paths must create uncertainty before any version is emitted, regardless of their position in metadata precedence.
>
> 5. **P8-C5 — Important: unpacked-egg handling still misses entries and reverses precedence.**
>    **Location:** `templates.rs:1090`, `dists()`.
>
>    These cases reproduced incorrect results without incompleteness flags:
>
>    - A symlinked `.egg` directory: normal **99.0**, application **1.0**.
>    - Lowercase or mixed-case `egg-info` inside an egg: normal **99.0**, application **1.0**.
>    - `EGG-INFO/METADATA` without `PKG-INFO`: normal **99.0**, application **1.0**.
>    - An egg containing both ordinary `demo_pkg-88.0.dist-info` and its own `EGG-INFO` version **99.0**: normal **88.0**, application **99.0**.
>
>    **Suggested fix:** classify actual egg entries case-insensitively, handle unsupported/symlinked layouts conservatively, and preserve Python's ordinary-info-before-egg-info precedence. A missing hardcoded `PKG-INFO` must not silently erase a recognised distribution.
>
> 6. **P8-C6 — Important: the read limit can manufacture a different valid version.**
>    **Location:** `templates.rs:1090`, `rd()`, `hdr()`.
>
>    A version header crossing the 65,536-byte boundary contained **99.0**, but the bounded read ended after **99**. Both application interfaces accepted **99**, with no truncation or uncertainty indication.
>
>    **Suggested fix:** detect incomplete reads and parse only complete header lines. Fail closed if the required header section cannot be established within the limit.
>
> 7. **P8-C7 — Important: header parsing mistakes continuations for independent fields.**
>    **Location:** `templates.rs:1090`, `hdr()`.
>
>    An indented `Version: 99.0` inside another header's continuation, followed by the actual `Version: 88.0`, produced **normal Python: 88.0; application: 99.0**. A Unicode line separator reproduced the same mismatch. A continued version was also shortened into an independently valid version.
>
>    **Suggested fix:** implement bounded metadata-header parsing with correct line and continuation rules, or reject unsupported syntax. Do not strip field-name whitespace or treat every `splitlines()` boundary as an email-header boundary.
>
> 8. **P8-C8 — Minor: hook inspection bypasses the reader's filesystem safeguards.**
>    **Location:** `templates.rs:1090`, `hook()`.
>
>    A FIFO named `sitecustomize.py` blocked the reader until my ten-second subprocess timeout. The new hook scans also lack the metadata scanner's entry budget.
>
>    **Suggested fix:** use bounded, nonblocking reads with regular-file checks and bound directory enumeration. Preserve supported stock-file symlinks through an explicit checked resolution policy.
>
> The remaining surveyed differences are acceptable within the established contract:
>
> - **First-module selection:** ordinary source hooks, packages and standalone compiled hooks failed closed. An earlier stock hook correctly shadowed a later hook. A clean symlink to the stock file worked.
> - **User-site gating:** enabled user hooks were detected; an isolated venv with the user site disabled correctly ignored `usercustomize`.
> - **Non-Debian hooks:** an unknown harmless source file failed closed. That compatibility cost is acceptable; the hash-related false-certainty cases above are not.
> - **Conservative rejection:** flat `EGG-INFO`, folded headers the reader cannot parse, and missing preferred metadata with an alternate file produced uncertainty rather than successful fallback.
> - **Previously accepted selection policy:** same-root duplicates and filename/name mismatches can differ from `importlib.metadata.version()`. P3/P4 explicitly accepted consistent selection by canonical metadata name and sorted order; I am not reopening that policy.
> - **Established limitations:** locale fallback, unsupported hooks, archive metadata, bounded output, and non-atomic snapshots remain acceptable when incompleteness is explicit. Whitespace, relative paths, nested `.pth` handling, ordinary flat egg-info, uppercase egg roots and trailing slashes passed the exercised cases.
>
> Checks and limits:
>
> - Unmodified source snapshot: **289 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Locked/offline workspace tests with **`-j 4`**, all-target clippy **`-D warnings`**, fmt and diff-whitespace checks passed.
> - **Five independent Rust test groups passed**, confirming the reproduced behaviours through actual probe/discovery interfaces.
> - Reused original P7 fixtures. Ordinary metadata parity remained **93 packages, no differences**.
> - Runtime: Debian **Python 3.13.5**, plus scratch interpreter layouts. No alternate Python versions, macOS or browser validation. This is the complete observed finding set, not proof of equivalence for arbitrary Python startup code.
> - No external requests, SSH, inference, registry traffic, deployment or migration. A filesystem-scope exception occurred: two harness-required skill instruction files under `~/.codex` were read. No credential, cookie or key material was read.
> - Removed **2.16 GiB** of build output. Reproductions and logs remain in the P8 scratch directory.
>
> **Code verdict (`c70f264..HEAD`): changes required. P4's design acceptance for Task 20a still stands.**
>
> Final verification: all **285 tracked-file hashes** match the initial snapshot; `git status --porcelain=v1 --untracked-files=all` is empty. Branch: `main`. HEAD: `64168f2bc815da81781a77c0082793fe01f2e6f1`.

---

## Part 2 — Response: owner decision 14

Rounds P2 to P8 held the Python reader to two goals at once: never let
Python run the environment's start-up files, and never differ from what
normal Python sees. The reviewer's own closing note says the finding set
is "not proof of equivalence for arbitrary Python startup code". For
arbitrary start-up code, both goals cannot hold. Every recogniser added to
reconcile them became something else that could be fooled (P8-C1 to C4).

The design does not require the first goal:
- Isolation from hostile code running as the same OS account is a
  non-goal (DESIGN 1, Non-goals; 7.3).
- The remote account is not a sandbox (3.1).
- The fixed `PATH` exists to resolve programs predictably, not to exclude
  the account's own code.
- Before P2, the M1 reader that was accepted ran `python3 -m pip show`
  under a normal start-up. P1-D2's real defect was the working directory,
  which was the account's home; that is fixed, and commands run from `/`.

The owner therefore chose (DESIGN section 13, item 14) to let the host's
normal Python report package versions:
- **The reader.** `pip_version` and `pip_list` run `python3 -c <fixed
  reader>` from `/` with the fixed environment. The reader uses
  `importlib.metadata`, so its answers are what that Python sees by
  construction.
- **Start-up files.** They run, as they do whenever that account runs
  Python. That is the same trust as a `registry_version` probe running
  installed software. pip itself never runs.
- **Memory cap.** The address space is capped at 1 GiB before any metadata
  is read.
- **Kept from earlier rounds:**
  - one selection rule for both modes (the first canonical metadata `Name`
    in `sys.path` order), as P3 and P4 accepted;
  - fail-closed handling of a distribution whose metadata cannot be read,
    before the match;
  - the `entries`, `truncated`, `unreadable` and `uncertain` contract, and
    the cap of 1000.
- **Approval.** The result stays `metadata_only` and is never
  approval-ready by itself.

Effect on the P8 findings:
- C1 to C5 and C8 concerned the static scanner's imitation of start-up and
  its own file handling. That code is gone.
- C6 and C7 concerned its own header parser and bounded reads. Metadata is
  now parsed by `importlib.metadata` itself.

**Tests** (`crates/ud-adapters/tests/local.rs`):
- `python_reports_match_normal_python` requires the probe and discovery to
  equal a normal Python start-up across the review fixtures: a plain
  layout, a `.pth` path line, a BOM, a symlinked `.pth`, a long `.pth`, a
  `.pth` `import` line, `usercustomize`, an archive root, an unpacked egg
  and an upper-case suffix.
- `venv_layouts_match_normal_python` is kept.
- `unreadable_metadata_before_the_match_fails_closed`.
- `huge_metadata_hits_the_memory_cap` is a smoke test: it would also pass
  without the cap on a machine with enough memory.
- The cap, truncation and canonical-name tests are kept.
- The working-directory test (`python_module_in_home_is_not_imported`) is
  kept.

Tests that asserted the reversed rule, that start-up files never run, are
removed. Mutations caught:
- continuing past an unreadable distribution;
- keeping versions after one;
- naive canonical names;
- running the old static scan (`-I -S`) in place of normal Python.

**State:** 282 workspace tests pass (2 ignored helpers) under umask 0022.
Clippy and fmt are clean. On the disposable Debian test VM, the reader
matched pip: 37 packages, `requests 2.32.3`, with nothing unreadable or
uncertain.
