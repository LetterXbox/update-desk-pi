# GPT-6 Astra review P9: findings and responses

- **Review:** GPT-6 Astra, round P9 (2026-10-26). It reviewed owner
  decision 14 and the new Python reader ([astra-p8.md](astra-p8.md),
  Part 2).
- **Reviewed:** through `09ba7b4`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:**
  - Code changes required: 1 Important (C1) and 2 Minor (C2, C3). No
    Critical findings.
  - **Decision 14's argument: sound.**
  - P4's design acceptance for Task 20a stands.
- **Responses:** Opus 5.5, in the commit that adds this file.

Part 1 reproduces the review text. Links to local absolute paths are
rewritten as repository-relative `file:line` references, or removed where
they pointed at reviewer scratch files; nothing else is changed.

---

## Part 1 — Review text (P9)

> **P9: changes required. One Important finding and two Minor findings; no Critical findings. Decision 14's argument is sound. The repository is unchanged.**
>
> 1. **P9-C1 — Important: the probe can report a version different from the reader's value.**
>    Location: `crates/ud-core/src/templates.rs:1102`.
>
>    The regex accepts the first `Version: <non-whitespace token>` anywhere in stdout. Independent tests through the actual application APIs reproduced:
>
>    - Metadata containing `Version: 1.0 invalid`: discovery preserves `1.0 invalid`, but the probe reports **`1.0` as `MetadataOnly`**.
>    - An installed startup hook printing `Version: 99.0`, with package metadata **1.0**: the probe reports **99.0**. Discovery correctly rejects the contaminated output.
>
>    These are output-protocol defects, not objections to running normal Python or differences involving the removed scanner.
>
>    **Suggested fix:** return structured JSON in version mode and parse the entire response strictly. Preserve the complete version value; reject malformed values or unexpected startup output rather than accepting a valid-looking fragment. Add both regression cases.
>
> 2. **P9-C2 — Minor: the memory cap raises an existing lower soft limit.**
>    Location: `crates/ud-core/src/templates.rs:1068`, resource-limit setup.
>
>    With a **64 MiB soft limit and unlimited hard limit**, the reader raises the soft limit to **1 GiB**. This unnecessarily relaxes an existing resource constraint. A lower hard limit is respected.
>
>    **Suggested fix:** choose the minimum of 1 GiB and both existing finite limits. Test the effective limit during metadata access; the existing malformed-file smoke test alone cannot establish that the cap is active.
>
> 3. **P9-C3 — Minor: stale documentation contradicts the new reader.**
>    Location: `crates/ud-adapters/src/discovery.rs:51`.
>
>    The comment still says "no package code runs" and describes pip's JSON shape. Startup hooks can now import installed package code, and the output is the application's completeness envelope.
>
>    **Suggested fix:** describe normal startup, the trusted-account boundary and the actual envelope. Also replace stale `pip show` descriptions in `docs/DESIGN.md:316` and `docs/PLAN.md:481` with the metadata reader.
>
> **Decision 14 assessment:** sound within the stated threat model. The assistant cannot write startup files, alter the fixed environment or substitute arbitrary executables through exploration. Package-name arguments remain data. A remote publisher cannot cause execution merely by changing fetched release metadata; executable startup content must already have reached the installed Python environment through a separate installation or write capability. Trusting that installed environment is consistent with registry probes and M1's normal-startup pip invocation.
>
> This is trust in installed software, not a sandbox guarantee. Startup hooks may have effects, including writes or network activity, but decision 14 does not create a new installation, arbitrary-command or approval capability. Results remain `metadata_only`; they cannot authorize updates.
>
> The remaining requested checks were satisfactory within these limits:
>
> - Both modes share canonical-name selection in `importlib.metadata` enumeration order. Unreadable discovered distributions before a match fail closed; discovery preserves uncertainty and the 1000-entry cap.
> - The 1 GiB limit is active before the reader's metadata access, **after Python startup**. Missing `RLIMIT_AS` or a failed `setrlimit` silently permits uncapped operation. I simulated these portability paths; I did not test macOS. DESIGN's unqualified "memory cap" wording should acknowledge this best-effort behavior.
> - Missing `importlib.metadata` fails closed: `Unknown / exit_1` for the probe and a failed discovery.
> - Metadata FIFOs reach the transport timeout: no version is reported, and discovery fails. This is bounded failure, although slower than the removed scanner.
> - DESIGN 7.8, decision 14 and PLAN Task 7 agree. README and REQUIREMENTS contain no explicit requirement to suppress Python startup. Their read-only language describes permitted operations, not isolation from trusted installed code.
>
> Verification:
>
> - Unmodified source snapshot: **282 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Locked/offline workspace tests with **`-j 4`**, workspace/all-target clippy **`-D warnings`**, fmt and diff-whitespace checks passed.
> - **Six independent Rust checks passed**, confirming the findings and failure paths; additional Python fixtures checked resource-limit behavior.
> - Runtime coverage: Debian Python **3.13.5**. No native macOS, alternate Python-version or browser validation.
> - No external requests, SSH connections, inference, registry traffic, deployment, migration or prohibited-directory reads.
> - Removed **2.162 GiB** of build output. Evidence remains in the P9 scratch directory.
>
> **Code verdict (`c70f264..HEAD`): changes required. Decision 14: sound. P4's design acceptance for Task 20a still stands.**
>
> Final integrity check: all **286 tracked-file hashes** match the initial snapshot. `git status --porcelain=v1 --untracked-files=all` is empty; branch **`main`**; HEAD **`09ba7b49a3d08a3b3dbfc0bea091ce73a7cd3b43`**.

---

## Part 2 — Response matrix

| # | Finding | Response | Tests | Status |
|---|---|---|---|---|
| P9-C1 | The probe could take a fragment or foreign output | The probe's parser now requires the whole of stdout to be exactly `Version: <non-whitespace>\n` (`\AVersion: (\S+)\n\z`). Any other output, such as a start-up file printing its own line, makes the probe fail. In the reader, a version containing whitespace is malformed and treated as unreadable in both modes, so the probe fails and discovery counts it as unreadable. A strict whole-output line was chosen over JSON in version mode because it keeps the existing `Parser::Regex` path and gives the same strictness. | `malformed_version_and_extra_output_are_rejected`: `1.0 invalid` gives no version from the probe and none from discovery; a `usercustomize` printing `Version: 99.0` makes the probe fail and discovery fail. Red before the fix. Mutations: the old unanchored pattern fails it; dropping the whitespace check fails it. | Resolved |
| P9-C2 | The cap raised a lower soft limit | The soft limit becomes the minimum of 1 GiB and both existing finite limits; the hard limit is unchanged. | `memory_cap_never_raises_a_lower_limit` runs the reader's own set-up code (everything before `import importlib.metadata`): 1 GiB by default, and a 256 MiB soft limit stays 256 MiB. Red before the fix. Mutation: considering only the hard limit fails it. | Resolved |
| P9-C3 | Stale descriptions | The discovery comment describes normal start-up, the account boundary and the envelope. DESIGN 3.3 and PLAN Task 4 say "Python's `importlib.metadata`" or "the Python metadata reader" instead of `pip show`. DESIGN 7.8 and the reader's documentation call the memory cap best effort, uncapped where `RLIMIT_AS` is missing (macOS, for example). | Doc review. | Resolved |

**State after the responses:** 284 workspace tests pass (2 ignored helpers)
under umask 0022. Clippy and fmt are clean. On the disposable Debian test
VM, the reader's version output was exactly `Version: 2.32.3\n`, and the
listing matched pip at 37 packages, with nothing unreadable or uncertain.

**Not verified:** macOS, and Python versions other than 3.13.
