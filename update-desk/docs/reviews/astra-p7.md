# GPT-6 Astra review P7: findings and responses

- **Review:** GPT-6 Astra, round P7 (2026-10-26), verifying the code
  answers to P6 ([astra-p6.md](astra-p6.md)).
- **Reviewed:** through `cf4c184`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** code changes required: 2 Important (C1, C2) and 1 Minor (C3).
  No Critical findings. P4's design acceptance for Task 20a stands. P6-C1
  and P6-C2 were resolved. The other edge cases the reviewer was asked to
  examine were judged acceptable (see Part 1).
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references, or removed where
they pointed at reviewer scratch files; nothing else is changed.

---

## Part 1 — Review text (P7)

> **P7: changes required. Two Important findings and one Minor finding; no Critical findings.** The repository is unchanged.
>
> P6 dispositions:
>
> - **P6-C1 — Resolved for the reported cases.** Reused fixtures confirm BOM-prefixed paths select `99.0`. Symlinked, oversized and unreadable `.pth` files now produce exit 4; discovery reports unreadability and withholds versions.
> - **P6-C2 — Resolved.** ZIP roots now prevent successful fallback and produce incomplete discovery results. Zipped eggs receive the same conservative treatment.
>
> **P7-C1 — Important: skipped startup hooks still permit successful fallback.**
>
> Location: `crates/ud-core/src/templates.rs:1077`, `pth()` and `roots()`.
>
> A `.pth` line containing `import sys; sys.path.insert(0, ...)` adds an earlier package location during normal startup. The reader skips it without recording uncertainty. Both space and tab `import` variants reproduced this. A `usercustomize.py` that prepends the directory reproduced it independently.
>
> In each case, normal Python selected **99.0**, while the actual application probe and discovery reported **1.0**, with `capped: false`, `unreadable: 0`, and `uncertain: 0`. Suppressing hook execution remains correct; claiming reliable precedence despite that suppression is the gap. `sitecustomize` is likewise disabled without a completeness indication, although that variant was not independently reproduced.
>
> **Suggested fix:** preserve the no-execution boundary, but mark unsupported startup hooks as uncertainty unless their lack of effect can be established safely. Fail version lookup and withhold discovery versions where those hooks could change precedence.
>
> **P7-C2 — Important: unpacked egg roots silently lose their metadata.**
>
> Location: `crates/ud-core/src/templates.rs:1077`, `dists()`.
>
> A normal `.pth` path points to `demo_pkg-99.0.egg/`, containing `EGG-INFO/PKG-INFO`. Python recognizes that distribution. The scanner only accepts names ending in `.dist-info` or `.egg-info`, so it ignores `EGG-INFO`.
>
> Normal Python selected **99.0**; both application interfaces reported **1.0**, with all completeness flags clear.
>
> **Suggested fix:** read unpacked egg metadata using the existing bounded, non-executing safeguards, or explicitly mark such roots unsupported and prevent fallback.
>
> **P7-C3 — Minor: case-sensitive metadata suffix matching misses Python-recognized entries.**
>
> Location: `crates/ud-core/src/templates.rs:1077`, the entry filter and metadata-file selection.
>
> With `demo_pkg-99.0.DIST-INFO/METADATA` in the earlier root, Python selected **99.0**, but the application reported the later **1.0** without uncertainty. This is an unusual layout, but Python's metadata finder accepts it.
>
> **Suggested fix:** classify suffixes case-insensitively while preserving actual filesystem paths, including when choosing `METADATA` versus `PKG-INFO`.
>
> The other requested edge cases were acceptable within the tested scope:
>
> - **Locale fallback:** a locally generated ISO-8859-1 locale let Python read a Latin-1 `.pth` path. The reader returned exit 4 and uncertainty. This is a compatibility limitation, not silent fallback.
> - **Whitespace and relative paths:** relative paths, leading-space directory names, trailing whitespace, comments, blank lines, CRLF and Unicode line separators matched Python 3.13. Import-line recognition matched; suppressed effects are C1.
> - **Nested `.pth` files:** neither reader recursively processes them merely because their directory appears on a path line. No gap.
> - **Egg files:** flat `.egg-info` worked; zipped eggs failed conservatively; unpacked eggs are C2.
> - **Disappearing roots:** disappearance before scanning produced the same fallback in Python and the reader. Disappearance after metadata enumeration produced exit 4 and uncertainty. These checks do not establish atomic inventory snapshots.
>
> **Code verdict (`c70f264..HEAD`): changes required. P4's design acceptance for Task 20a still stands.**
>
> Checks and limits:
>
> - Unmodified source snapshot: **286 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Locked/offline builds with `-j 4`; workspace/all-target clippy with `-D warnings`, fmt and diff whitespace checks passed.
> - **Five independent Rust checks passed**, reproducing findings through the actual probe/discovery interfaces and checking supported cases.
> - Reused Python regression fixtures; ordinary metadata parity remained **93 packages, no differences**.
> - Runtime coverage: Debian Python **3.13.5**; no alternate Python versions, macOS or browser validation.
> - No external requests, SSH, inference, registry traffic or prohibited-directory reads. Removed **2.16 GiB** of build output. Evidence remains in the P7 scratch directory.
>
> Final verification: all **284 tracked-file hashes** match the initial snapshot; `git status --porcelain=v1 --untracked-files=all` is empty. Branch: `main`. HEAD: `cf4c184afa39e3bafbc1fe6183e72b17bccbd77f`.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P7-C1 | Skipped start-up hooks allowed fallback | Hooks are still never run. A hook that could change the path now makes precedence uncertain: it counts as unreadable ahead of all roots, so the version check fails and discovery withholds versions. Stock Debian ships a `sitecustomize` (a crash-report hook) and setuptools namespace-package `.pth` lines, and neither changes the path, so known-harmless forms are recognised:<br>• `.pth` `import` lines matching setuptools' namespace-package template statement by statement, the setuptools `distutils-precedence` shim, or `import _virtualenv`;<br>• the first `sitecustomize` on the final path, when it is `sitecustomize.py` with the stock Debian content (SHA-256 `43d81125…`, checked on this server and on the test VM).<br>Any other `import` line, any other `sitecustomize` (including compiled forms or packages), and any `usercustomize` while the user site is on count as uncertain. | `path_changing_hooks_make_precedence_uncertain`: `.pth` `import` lines with a space and with a tab, and a `usercustomize` that prepends the 99.0 directory, must report no version and withhold it in discovery. The `sitecustomize` case asserts the invariant that the reported version is never different from normal Python's; on Debian, the stock `sitecustomize` comes first, so normal Python and the reader both report 1.0. `known_harmless_pth_lines_keep_results_certain`: the namespace template and the distutils shim keep results certain. The older tests that planted a `usercustomize` and an `import` `.pth` now expect fail-closed results. Mutations: every line harmless, no `usercustomize` check, nothing harmless, and an empty `sitecustomize` allowlist (which makes every probe on Debian uncertain, so the detection is active) each fail. | Resolved |
| P7-C2 | Unpacked egg roots ignored | A root that is a real directory named `*.egg` contributes its `EGG-INFO/PKG-INFO`, with the same bounded, non-following read; an unreadable one is unreadable. Zipped eggs stay unreadable roots. | `unpacked_egg_and_uppercase_suffix_roots_are_read` (egg added by a `.pth` path line; matches normal Python's 99.0). Mutation: no egg support fails it. | Resolved |
| P7-C3 | Case-sensitive suffix | Suffixes are classified case-insensitively, including the choice between `METADATA` and `PKG-INFO`; filesystem paths keep their case. | The same test's `.DIST-INFO` case matches normal Python. Mutation: case-sensitive matching fails it. | Resolved |

**Accepted limitations** (from the reviewer's P7 survey, now documented on
`PY_METADATA_CODE`):
- `.pth` files Python reads through its locale fallback, a known
  compatibility limitation, fail closed.
- Hooks that do not change the path but are not in the recognised forms
  still make results uncertain.
- The reader does not take an atomic snapshot of the environment.

**State after the responses:** 289 workspace tests pass (2 ignored helpers)
under umask 0022. Clippy and fmt are clean. On the disposable Debian test
VM, the stock `sitecustomize` has the allowlisted hash, and the reader
matched pip: 37 packages, `requests 2.32.3`, with nothing unreadable or
uncertain.

**Not verified:** Python versions other than 3.13, other distributions'
stock `sitecustomize` files (they would make results uncertain until
added), and macOS.
