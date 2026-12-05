# GPT-6 Astra review P10: acceptance

- **Review:** GPT-6 Astra, round P10 (2026-10-26), verifying the code
  answers to P9 ([astra-p9.md](astra-p9.md)).
- **Reviewed:** through `52ca2bb`. The reviewer reported a clean checkout
  with HEAD unchanged.
- **Verdict:** **code accepted** (`c70f264..HEAD`), with one nonblocking
  Minor documentation finding (P10-C1). No Critical or Important findings.
  Decision 14 remains sound, and P4's design acceptance for Task 20a stands.
- **Response:** P10-C1 is fixed in the commit that adds this file
  (`probes.rs` module comment).

## Review text (P10)

> **P10: accepted, with one nonblocking Minor documentation finding. No Critical or Important findings.**
>
> - **P9-C1 resolved.** The parser requires the complete stdout response. Reused P9 reproductions now reject both `1.0 invalid` and the startup hook's competing `Version: 99.0`. Discovery rejects contaminated output too.
> - **P9-C2 resolved.** The cap takes the minimum of 1 GiB and both finite limits, preserving the hard limit. Metadata access retained the existing **64 MiB** soft limit; six finite/unlimited combinations also passed.
> - **P9-C3 resolved at the cited locations.** Discovery, DESIGN and PLAN now describe the actual reader and its trust boundary. One additional stale reference remains below.
>
> **P10-C1 — Minor, nonblocking:** `crates/ud-adapters/src/probes.rs:7` still describes `pip show`. A maintainer consulting this module would infer that probing depends on pip, although the implementation uses `importlib.metadata`. **Suggested fix:** replace `pip show` with "the Python metadata reader."
>
> The requested protocol checks found no further functional defect:
>
> - **stderr:** a competing version line cannot override stdout; stderr alone supplies no version. Diagnostics remain in probe evidence.
> - **Trailing `\r`:** rejected in the wire response. CRLF metadata is normalized by Python before output.
> - **Unicode whitespace:** all 29 characters recognized by Python's `re` were rejected by the reader. Rust's regex recognizes 25; the difference is U+001C–U+001F, which Python rejects before emitting output.
> - **List-mode startup output:** banners, extra JSON, trailing text and a BOM fail parsing. JSON permits surrounding whitespace, which leaves the reported object unchanged.
>
> **Code verdict (`c70f264..HEAD`): accepted. Decision 14 remains sound within the documented trust boundary. P4's design acceptance for Task 20a still stands.**
>
> Checks and limits:
>
> - Unmodified source snapshot: **284 passed, 0 failed, 2 ignored under each of umask 0077 and 0022**. Two reported passes are browser-gated early returns.
> - Locked/offline workspace tests with `-j 4`, workspace/all-target clippy with `-D warnings`, fmt and diff-whitespace checks passed.
> - **12 independent Rust checks passed**, including adapted P9 reproductions; also exercised 43 Python scenarios and the resource-limit matrix.
> - Runtime coverage: Debian Python **3.13.5**. No native macOS, alternate-Python or browser validation. Review focused on P9 responses and targeted regressions.
> - No external requests, SSH connections, inference, registry traffic or prohibited-directory reads.
> - Removed **2.332 GiB** of build output. Evidence remains in the P10 scratch directory.
>
> Final integrity: all **287 tracked-file hashes unchanged**; `git status --porcelain=v1 --untracked-files=all` empty; branch **`main`**; HEAD **`52ca2bb756e5c2797b7a1eabd66be2f6ca1c4dfb`**.

## Summary of the P series

| Round | Scope | Outcome | Answer |
|---|---|---|---|
| P1 | `c70f264..d32e33c`: owner-trial fixes; AI-assisted discovery and update design | Code changes required; design changes required | `bd65bbd`, `b0f4924` (owner decision 13) |
| P2 | through `b0f4924` | Execution context in fingerprints; pip user site; unpinned safeguards | `3fe8547`, `b9835a7` |
| P3 | through `b9835a7` (the first attempt was blocked by a content filter) | Reader shadowing and bounds; paired candidate contract | `6c402ef`, `6fdf3a6` |
| P4 | through `6fdf3a6` | **Design accepted for Task 20a**; reader venv and fallback issues | `b3d63ba` |
| P5 | through `b3d63ba` | Venv precedence and layouts | `4449d7e` |
| P6 | through `4449d7e` | `.pth` handling and archive roots | `cf4c184` |
| P7 | through `cf4c184` | Start-up hooks; eggs; suffix case | `339c010`, `64168f2` |
| P8 | through `64168f2` | Recognisers fooled; the static approach cannot converge | `09ba7b4` (owner decision 14) |
| P9 | through `09ba7b4` | **Decision 14 sound**; output protocol; memory cap | `52ca2bb` |
| P10 | through `52ca2bb` | **Code accepted** | this commit |

**Lesson carried forward.** Rounds P2 to P8 tried to imitate a runtime's
behaviour without running it, and every new rule became a new place to be
wrong. When a check must match what installed software sees, run that
software under the documented trust boundary, and spend the review effort
on that boundary.
